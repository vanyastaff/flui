//! The maps of an application load a tile once, keep it once and give it back as memory runs short.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::rc::Rc;

use flui_map::{Attribution, Map, MapLayer, MapStyle, MapView, VectorSource};
use flui_painting::DrawOp;
use flui_platform::SystemNotice;
use flui_platform::testing::{ScriptedHttp, ScriptedResponse};
use flui_sdk::foundation::memory::MemoryPressureLevel;
use flui_sdk::painting::styling::Color;
use flui_sdk::view::BoxedView;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{Row, SizedBox};
use flui_testing::scenario::WindowSpec;

use crate::common::tile_writer::{self, Is};
use crate::common::{Tile, VIEW, World, address, camera, hold_all, server, source};

/// Which of two views are there.
type Shown = Rc<Cell<[bool; 2]>>;

/// A window with a view on the left and one on the right, which come and go as the page is built again.
fn two(
    server: ScriptedHttp,
    shown: &Shown,
    of: impl Fn(&Map, usize) -> MapView + 'static,
) -> World {
    let shown = Rc::clone(shown);
    let window = WindowSpec::new(VIEW, VIEW);
    let views = move |map: &Map, _| {
        let view = |side: usize| -> BoxedView {
            let size = SizedBox::new(256.0, 512.0);
            if shown.get()[side] {
                size.child(of(map, side)).boxed()
            } else {
                size.boxed()
            }
        };
        Row::new((view(0), view(1)))
    };
    World::in_window(server, camera(0.0, 0.0, 2.0), window, views)
}

fn pictures(map: &Map, _side: usize) -> MapView {
    MapView::new(map, source())
}

fn once_each(asked: &[Tile]) -> bool {
    asked.iter().collect::<BTreeSet<_>>().len() == asked.len()
}

/// Red-check: a view loads for itself.
/// ```diff
/// src/loader.rs
/// -            .find(|there| there.source.has_the_tiles_of(source) && there.format == format)
/// +            .find(|_| false)
/// ```
#[test]
fn a_tile_that_two_views_show_is_asked_for_once() {
    let shown = Rc::new(Cell::new([true, true]));
    let mut world = two(server(), &shown, pictures);
    world.until_quiet();
    let asked = world.asked();
    assert!(once_each(&asked), "{asked:?}");
    // And it is on the screen twice.
    let tiles = world.tiles();
    let twice = tiles.iter().filter(|&&tile| tile == (2, 1, 1)).count();
    assert_eq!(twice, 2, "{tiles:?}");
}

/// Red-check: tiles go with the last view of them.
/// ```diff
/// src/loader.rs
/// -        let mut free = self.keeps.saturating_sub(bytes(&seen));
/// +        let mut free = bytes(&seen).min(0);
/// ```
#[test]
fn a_page_that_comes_back_has_its_map() {
    let shown = Rc::new(Cell::new([true, false]));
    let mut world = two(server(), &shown, pictures);
    world.until_quiet();
    let (asked, tiles) = (world.asked().len(), world.tiles());
    shown.set([false, false]);
    world.map().jump_to(camera(0.0, 0.1, 2.0));
    world.t.pump();
    world.t.pump();
    assert_eq!(world.tile_pictures().len(), 0);
    shown.set([true, false]);
    world.map().jump_to(camera(0.0, 0.0, 2.0));
    world.t.pump();
    world.t.pump();
    assert_eq!(world.tiles(), tiles, "at once");
    world.until_quiet();
    assert_eq!(world.asked().len(), asked);
}

/// Red-check: a map does not hear of it.
/// ```diff
/// src/loader.rs
/// -            loader.trim(0);
/// ```
#[test]
fn a_map_gives_back_what_it_does_not_show() {
    let shown = Rc::new(Cell::new([true, false]));
    let mut world = two(server(), &shown, pictures);
    let there_and_back = |world: &mut World| {
        world.map().jump_to(camera(0.0, 120.0, 4.0));
        world.until_quiet();
        let asked = world.asked().len();
        world.map().jump_to(camera(0.0, -120.0, 4.0));
        world.until_quiet();
        asked
    };
    let _ = there_and_back(&mut world);
    let asked = there_and_back(&mut world);
    assert_eq!(world.asked().len(), asked, "all was kept");
    let before = world.tile_pictures();
    let notice = SystemNotice::MemoryPressure(MemoryPressureLevel::Moderate);
    world.t.platform().notify(notice);
    world.until_quiet();
    assert_eq!(world.tile_pictures(), before, "what is shown stays");
    assert_eq!(world.asked().len(), asked, "and is not asked for again");
    let _ = there_and_back(&mut world);
    assert!(world.asked().len() > asked, "the rest was given back");
}

/// Tiles of shapes, in another colour on each side: what is loaded is the same.
///
/// Red-check: a view that goes takes what it waited for along.
/// ```diff
/// src/loader.rs
/// -        drop(own);
/// +        drop((own, self.loader.under_way.take()));
/// ```
#[test]
fn what_a_view_waited_for_comes_to_the_other() {
    let server = server();
    let land = vec![vec![[0, 0], [2048, 0], [2048, 2048], [0, 2048]]];
    let written = tile_writer::tile(&[("land", 4096, vec![(Is::Area, vec![], land)])]);
    for level in 0..3_u8 {
        for (x, y) in (0..1 << level).flat_map(|x| (0..1 << level).map(move |y| (x, y))) {
            server.respond(
                address((level, x, y)),
                ScriptedResponse::ok(written.clone()),
            );
        }
    }
    hold_all(&server);
    let shown = Rc::new(Cell::new([true, true]));
    let mut world = two(server, &shown, |map, side| {
        let color = if side == 0 { Color::RED } else { Color::BLUE };
        let style = MapStyle::new(Color::WHITE).layer(MapLayer::areas("land", color));
        let words = Attribution::new("© nobody");
        let source = VectorSource::try_new("https://tiles.test/{z}/{x}/{y}.png", words, style)
            .and_then(|source| source.try_levels(0..=2));
        MapView::new(map, source.expect("a source"))
    });
    world.until("they are asked for", |world| world.asked().len() == 5);
    let asked = world.asked();
    assert!(once_each(&asked), "{asked:?}");
    shown.set([false, true]);
    world.map().jump_to(camera(0.0, 0.1, 2.0));
    for _ in 0..20 {
        world.t.pump();
    }
    assert_eq!(world.asked(), asked, "nothing is asked for again");
    for &tile in &asked {
        world.server.release(&address(tile));
    }
    let is_shown = |world: &mut World| {
        let commands = world.t.frame().shown_commands();
        (commands.iter()).any(|it| matches!(it.command.op, DrawOp::AreaMesh { .. }))
    };
    world.until("the other shows them", is_shown);
    assert_eq!(world.asked()[..5], asked);
}
