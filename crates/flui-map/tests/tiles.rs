//! Which tiles a map asks for, in what order, and what it shows of them.

use std::cell::Cell;
use std::time::Duration;

use flui_map::{Attribution, MapView, TileSource};
use flui_platform::http::StatusCode;
use flui_platform::testing::ScriptedResponse;
use flui_protocol::geometry::LogicalPoint;
use flui_sdk::geometry::{Point, Rect};
use flui_sdk::widgets::{Center, Row, SizedBox};
use flui_testing::scenario::{DevicePixelRatio, HeldPointer, WindowSpec, find};

use crate::common::{
    Tile, TilePicture, VIEW, World, address, camera, hold_all, picture, picture_of, server,
};

/// The four round the middle of the world on level 2.
const MIDDLE: [Tile; 4] = [(2, 1, 1), (2, 1, 2), (2, 2, 1), (2, 2, 2)];

fn lies_at(tile_picture: &TilePicture, place: Rect) -> bool {
    // An opaque tile reaches a 64th of a point over its neighbours.
    let near = |a: f64, b: f64| (a - b).abs() < 0.02;
    near(tile_picture.place.left(), place.left())
        && near(tile_picture.place.top(), place.top())
        && near(tile_picture.place.right(), place.right())
        && near(tile_picture.place.bottom(), place.bottom())
}

#[test]
fn a_view_shows_the_tiles_of_its_place_side_by_side() {
    let mut world = World::new(camera(0.0, 0.0, 2.0));
    world.until_quiet();
    assert_eq!(world.tiles(), MIDDLE);
    for tile_picture in world.tile_pictures() {
        let (_, x, y) = tile_picture.tile;
        let corner = (f64::from(x - 1) * 256.0, f64::from(y - 1) * 256.0);
        let place = Rect::from_ltwh(corner.0, corner.1, 256.0, 256.0);
        assert!(
            lies_at(&tile_picture, place),
            "{tile_picture:?} is not at {place:?}"
        );
        assert_eq!(tile_picture.part, Rect::from_ltrb(0.0, 0.0, 1.0, 1.0));
        assert!((tile_picture.opacity - 1.0).abs() < f64::EPSILON);
    }
}

/// Each opaque tile reaches over the one to its right and the one below, which are drawn after
/// it: what the engine makes of one edge shared by two is a hole here and there.
///
/// Red-check: tiles that only touch.
///
/// ```diff
/// src/sheet.rs
/// -const REACH: f64 = 1.0 / 64.0;
/// +const REACH: f64 = 0.0;
/// ```
///
/// Red-check: a tile that reaches over one drawn before it hides the first row of its pixels.
///
/// ```diff
/// src/sheet.rs
/// -            .sort_unstable_by_key(|cell| (cell.row, cell.column));
/// +            .sort_unstable_by_key(|cell| (std::cmp::Reverse(cell.row), cell.column));
/// ```
#[test]
fn a_tile_reaches_under_the_next_two() {
    let mut world = World::new(camera(10.0, 30.0, 3.4));
    world.until_quiet();
    let tile_pictures = world.tile_pictures();
    let mut neighbours = 0;
    for (at, tile) in tile_pictures.iter().enumerate() {
        let (level, x, y) = tile.tile;
        for (next, reaches) in [((level, x + 1, y), true), ((level, x, y + 1), false)] {
            let Some(after) = tile_pictures.iter().position(|it| it.tile == next) else {
                continue;
            };
            neighbours += 1;
            let (place, other) = (tile.place, tile_pictures[after].place);
            let over = if reaches {
                place.right() - other.left()
            } else {
                place.bottom() - other.top()
            };
            assert!(over > 0.01, "{tile:?} and {:?}", tile_pictures[after]);
            assert!(
                after > at,
                "{tile:?} is drawn after {:?}",
                tile_pictures[after]
            );
        }
    }
    assert!(neighbours >= 4, "{tile_pictures:#?}");
}

/// Between two levels the tiles of the nearer one are drawn smaller or larger.
#[test]
fn a_zoom_between_two_levels_scales_the_tiles() {
    let mut world = World::new(camera(0.0, 0.0, 2.25));
    world.until_quiet();
    let side = 256.0 * 0.25_f64.exp2();
    let first = world
        .tile_pictures()
        .into_iter()
        .find(|it| it.tile == (2, 1, 1));
    let first = first.expect("the tile north-west of the middle");
    let corner = 256.0 - side;
    assert!(
        lies_at(&first, Rect::from_ltwh(corner, corner, side, side)),
        "{first:?}"
    );
}

/// Six at once, those nearest the middle first, then what may be wanted next.
#[test]
fn the_tiles_seen_are_asked_for_first_and_six_at_once() {
    let server = server();
    hold_all(&server);
    let mut world = World::with(server, camera(0.0, 0.0, 2.0), |view| view);
    for _ in 0..5 {
        world.t.pump();
    }
    let asked = world.asked();
    assert_eq!(asked.len(), 6, "{asked:?}");
    let mut first = asked[..4].to_vec();
    first.sort_unstable();
    assert_eq!(first, MIDDLE);
    assert_eq!(asked[4], (0, 0, 0), "what stands in after a step");
    world.server.release(&address(asked[0]));
    world.until("the first is here", |world| world.asked().len() > 6);
    assert_eq!(world.asked().len(), 7, "one came, one is asked for");
}

/// A map moved away asks for what is seen now, and drops the requests of what is not.
///
/// Red-check: a request kept to its end holds one of the six places.
///
/// ```diff
/// src/loader.rs
/// -            (under_way.extract_if(.., |tile, _| !is_wanted(tile))).collect()
/// +            (under_way.extract_if(.., |tile, _| is_wanted(tile) && false)).collect()
/// ```
#[test]
fn a_map_that_moved_drops_what_it_no_longer_wants() {
    let server = server();
    hold_all(&server);
    let mut world = World::with(server, camera(0.0, 0.0, 4.0), |view| view);
    for _ in 0..5 {
        world.t.pump();
    }
    let before = world.asked().len();
    world.map().jump_to(camera(60.0, 120.0, 4.0));
    for _ in 0..5 {
        world.t.pump();
    }
    // The one tile far above both serves both.
    assert!(world.server.abandoned() >= before - 1);
    let asked = world.asked().split_off(before);
    assert!(
        asked.iter().all(|tile| tile.1 > 8 || tile.0 < 4),
        "{asked:?}"
    );
}

/// A map that goes out, or flies away, over levels nobody has asked for shows its place from further above
/// until their tiles come, and none of the view is empty in between.
///
/// Red-check: only what is seen and its neighbours are held.
/// ```diff
/// src/sheet.rs
/// -            add_spans(rest, view, coarser, above);
/// +            let _ = (coarser, &above);
/// ```
#[test]
fn a_map_that_goes_out_is_never_empty() {
    let is_covered = |world: &mut World| {
        let tile_pictures = world.tile_pictures();
        let steps = || (1..16).map(|step| f64::from(step) * f64::from(VIEW) / 16.0);
        steps().all(|x| {
            let at = |y| Point::new(x, y);
            steps().all(|y| tile_pictures.iter().any(|it| it.place.contains(at(y))))
        })
    };
    let from = camera(38.7, -9.1, 5.0);
    for to in [camera(38.7, -9.1, 1.4), camera(41.7, 44.8, 5.0)] {
        let server = server();
        let mut world = World::with(server.clone(), from, |view| view);
        world.until_quiet();
        hold_all(&server);
        let before = world.tiles();
        world.map().go_to(to);
        // Six seconds: longer than it goes.
        for frame in 0..360 {
            world.t.pump();
            assert!(is_covered(&mut world), "frame {frame}: {:?}", world.tiles());
        }
        assert_eq!(world.rests_at(), to);
        let after = world.tiles();
        assert!(before.iter().all(|tile| !after.contains(tile)), "{after:?}");
    }
}

/// A tile the source has none of is asked for once, and what is above it shows its place.
///
/// Red-check: a blank taken for a failure is asked for again and again.
///
/// ```diff
/// src/loader.rs
/// -            404 | 410 => Lack::None,
/// +            410 => Lack::None,
/// ```
#[test]
fn a_blank_is_asked_for_once_and_the_tile_above_stands_in() {
    let server = server();
    let blank = (2, 1, 1);
    server.respond(
        address(blank),
        ScriptedResponse::Respond {
            status: StatusCode::NOT_FOUND,
            body: Vec::new(),
        },
    );
    let mut world = World::with(server, camera(0.0, 0.0, 2.0), |view| view);
    world.until_quiet();
    let stands_in = world.tile_pictures()[0];
    assert_eq!(stands_in.tile, (0, 0, 0), "it lies under the others");
    assert_eq!(stands_in.part, Rect::from_ltrb(0.25, 0.25, 0.5, 0.5));
    assert!(lies_at(&stands_in, Rect::from_ltwh(0.0, 0.0, 256.0, 256.0)));
    world.t.pump_for(Duration::from_mins(30));
    assert_eq!(world.server.requests_to(&address(blank)), 1);
}

/// A server that has too much to do is left alone for half a minute.
///
/// Red-check: a tile that was on its way as the server said so ends the quiet.
///
/// ```diff
/// src/tiles.rs
/// -        if self.quiet.is_some_and(|quiet| quiet.until <= asked) {
/// +        if self.quiet.is_some() {
/// ```
#[test]
fn a_server_that_asks_for_quiet_gets_it() {
    let server = server();
    let busy = |status| ScriptedResponse::Respond {
        status,
        body: Vec::new(),
    };
    let tiles: Vec<Tile> = MIDDLE.into_iter().chain([(0, 0, 0)]).collect();
    for &tile in &tiles {
        server.respond(
            address(tile),
            busy(StatusCode::try_new(429).expect("a status")),
        );
    }
    let mut world = World::with(server, camera(0.0, 0.0, 2.0), |view| view);
    for _ in 0..10 {
        world.t.pump();
    }
    let asked = world.asked().len();
    assert!(asked <= 6, "{:?}", world.asked());
    world.t.pump_for(Duration::from_secs(25));
    assert_eq!(world.asked().len(), asked);
    world.t.pump_for(Duration::from_secs(10));
    world.until("it is asked again", |world| world.asked().len() > asked);
}

/// Past the 180th meridian the world goes on.
#[test]
fn the_world_repeats_past_the_180th_meridian() {
    let mut world = World::new(camera(0.0, 180.0, 2.0));
    world.until_quiet();
    assert_eq!(world.tiles(), [(2, 0, 1), (2, 0, 2), (2, 3, 1), (2, 3, 2)]);
    let west = world
        .tile_pictures()
        .into_iter()
        .find(|it| it.tile == (2, 3, 1));
    let place = Rect::from_ltwh(0.0, 0.0, 256.0, 256.0);
    assert!(lies_at(&west.expect("the last column"), place));
}

/// A display of more than one pixel a point asks for the denser pictures of a source that has
/// them, and lays them where the others would be.
#[test]
fn a_dense_display_asks_for_dense_tiles() {
    let server = server();
    for (level, x, y) in MIDDLE.into_iter().chain([(0, 0, 0)]) {
        let dense = format!("https://tiles.test/{level}/{x}/{y}@2x.png");
        server.respond(dense, ScriptedResponse::ok(picture((level, x, y))));
    }
    let mut world = World::in_window(
        server,
        camera(0.0, 0.0, 2.0),
        WindowSpec::new(VIEW, VIEW).scale(DevicePixelRatio::try_new(2.0).expect("a ratio")),
        |map, _| {
            let source = TileSource::try_new(
                "https://tiles.test/{z}/{x}/{y}{r}.png",
                Attribution::new("© nobody"),
            );
            // Three levels, so that no ring round the view is wanted from past the scripted ones.
            let source = source.and_then(|source| source.try_levels(0..=2));
            MapView::new(map, source.expect("a source"))
        },
    );
    world.until("the four are here", |world| {
        world.tile_pictures().len() == 4
    });
    let asked = world.server.requests();
    assert!(
        asked[..4]
            .iter()
            .all(|it| it.url.as_str().ends_with("@2x.png")),
        "{:?}",
        asked[0].url
    );
    // In pixels of the display: each of the server's has its own.
    let widths = Vec::from_iter(
        world
            .tile_pictures()
            .iter()
            .map(|tile_picture| tile_picture.place.width()),
    );
    assert!(
        widths.iter().all(|width| (width - 512.0).abs() < 0.04),
        "{widths:?}"
    );
}

/// Two views of one map have one middle, each its own size, and a finger on one moves both.
#[test]
fn two_views_show_one_map() {
    let mut world = World::in_window(
        server(),
        camera(0.0, 0.0, 2.0),
        WindowSpec::new(VIEW, VIEW),
        |map, source| {
            Row::new((
                SizedBox::new(256.0, 512.0).child(MapView::new(map, source.clone())),
                SizedBox::new(256.0, 256.0).child(MapView::new(map, source)),
            ))
        },
    );
    world.until_quiet();
    let middle = |world: &mut World, left: bool| {
        let tile_pictures = world.tile_pictures();
        let mut of_view = (tile_pictures.iter()).filter(|it| it.tile == (2, 2, 2));
        let first = of_view.next().expect("in the first").place;
        let second = of_view.next().expect("in the second").place;
        if left { first } else { second }
    };
    let (first, second) = (middle(&mut world, true), middle(&mut world, false));
    assert!((first.left() - 128.0).abs() < 0.02 && (first.top() - 256.0).abs() < 0.02);
    assert!((second.left() - 384.0).abs() < 0.02);
    let finger = HeldPointer::touch();
    let at = |x: f64| LogicalPoint::new(x, 300.0);
    finger.press(&mut world.t, at(200.0));
    finger.sweep(&mut world.t, &[at(170.0), at(140.0), at(120.0)]);
    let (panned, too) = (middle(&mut world, true), middle(&mut world, false));
    assert!(panned.left() < first.left() - 20.0, "{panned:?}");
    let (by, other) = (first.left() - panned.left(), second.left() - too.left());
    assert!((by - other).abs() < 0.02, "{by} and {other}");
    finger.release(&mut world.t);
}

/// With pictures as large as a server's, what a view keeps for the next move is more than three
/// times what it shows, and all of it stays.
///
/// Red-check: a map that keeps by what it shows alone sends its neighbours away for each other
/// and asks for them at every frame, for as long as it is looked at.
///
/// ```diff
/// src/sheet.rs
/// -            let stays = shown().chain(lists.wishes.tiles.iter().copied());
/// +            let stays = shown();
/// ```
#[test]
fn a_map_at_rest_asks_for_nothing_again() {
    let server = server();
    for (x, y) in (5..=10).flat_map(|x| (5..=10).map(move |y| (x, y))) {
        let tile = (4, x, y);
        server.respond(address(tile), ScriptedResponse::ok(picture_of(tile, 512)));
    }
    let mut world = World::with(server, camera(0.0, 0.0, 4.0), |view| view);
    world.until_quiet();
    let mut asked = world.asked();
    let all = asked.len();
    asked.sort_unstable();
    asked.dedup();
    assert_eq!(asked.len(), all, "each once");
}

/// Of a picture no more than two pixels a point of its tile are kept, so what a map keeps is what
/// it counts.
///
/// Red-check: a server that sends large pictures decides how much memory a map takes.
///
/// ```diff
/// src/loader.rs
/// -            &ImageRequest::new(move |(wide, high)| (wide.min(most), high.min(most))),
/// +            &ImageRequest::new(move |size| if most == 0 { (1, 1) } else { size }),
/// ```
#[test]
fn a_picture_much_larger_than_its_tile_is_kept_smaller() {
    let server = server();
    for tile in MIDDLE {
        server.respond(address(tile), ScriptedResponse::ok(picture_of(tile, 1024)));
    }
    let mut world = World::with(server, camera(0.0, 0.0, 2.0), |view| view);
    world.until_quiet();
    let kept: Vec<_> = world
        .tile_pictures()
        .iter()
        .map(|tile_picture| tile_picture.pixels)
        .collect();
    assert_eq!(kept, [512; 4]);
}

/// Other words for the same tiles, as in another language, leave the tiles where they are.
///
/// Red-check: a source is another by its words.
///
/// ```diff
/// src/source.rs
/// -        self.address == other.address && tiles(self) == tiles(other)
/// +        self == other && tiles(self) == tiles(other)
/// ```
#[test]
fn other_words_leave_the_tiles() {
    let window = WindowSpec::new(VIEW, VIEW);
    let builds = Cell::new(0);
    let mut world = World::in_window(server(), camera(0.0, 0.0, 2.0), window, move |map, _| {
        builds.set(builds.get() + 1);
        let words = Attribution::new(format!("© nobody, {}", builds.get()));
        let source = TileSource::try_new("https://tiles.test/{z}/{x}/{y}.png", words);
        MapView::new(map, source.expect("a source"))
    });
    world.until_quiet();
    let asked = world.asked().len();
    assert!(world.t.try_rect(&find::text("© nobody, 1")).is_ok());
    // The page reads where the map is, and is built again.
    world.map().jump_to(camera(0.0, 0.01, 2.0));
    world.t.pump();
    assert_eq!(world.tile_pictures().len(), 6);
    world.until_quiet();
    assert!(world.t.try_rect(&find::text("© nobody, 2")).is_ok());
    assert_eq!(world.asked().len(), asked);
}

/// A map of no size, as in a panel that is folded, asks for nothing.
///
/// Red-check: the ring around nothing is four tiles.
///
/// ```diff
/// src/sheet.rs
/// -        if !self.scene.is_moving() && !seen.is_empty() {
/// +        if !self.scene.is_moving() {
/// ```
#[test]
fn a_map_of_no_size_asks_for_nothing() {
    let window = WindowSpec::new(VIEW, VIEW);
    let mut world = World::in_window(server(), camera(0.0, 0.0, 2.0), window, |map, source| {
        Center::new().child(SizedBox::new(0.0, 0.0).child(MapView::new(map, source)))
    });
    for _ in 0..5 {
        world.t.pump();
    }
    assert_eq!(world.asked(), []);
}
