//! A map over a scripted server whose tiles say in their colour which they are.

pub mod tile_writer;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::testing::try_eventually;
use flui_map::{Attribution, GeoPoint, Map, MapCamera, MapView, TileSource, Zoom};
use flui_painting::DrawOp;
use flui_platform::capability::ProviderContext;
use flui_platform::http::HttpCapability;
use flui_platform::testing::{ScriptedHttp, ScriptedResponse};
use flui_protocol::wait::{ClearedBy, UnsettledCause};
use flui_sdk::geometry::Rect;
use flui_sdk::view::BoxedView;
use flui_sdk::view::prelude::*;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};

/// The view: two tiles a side.
pub const VIEW: u32 = 512;
/// The levels of the server.
pub const LEVELS: u8 = 5;

/// How long [`World::until`] waits: for a hang, not for a slow machine.
const LIMIT: Duration = Duration::from_secs(30);
/// How many frames it runs between two pauses while the application is busy with itself.
const FRAMES_AT_ONCE: usize = 16;

/// A tile as the server counts it: level, column, row.
pub type Tile = (u8, u8, u8);

pub fn address((level, x, y): Tile) -> String {
    format!("https://tiles.test/{level}/{x}/{y}.png")
}

/// The one a request was for.
pub fn tile_of(address: &str) -> Tile {
    let path = address
        .strip_prefix("https://tiles.test/")
        .and_then(|path| path.strip_suffix(".png"));
    let mut parts = path
        .expect("a request to the server of the tiles")
        .split('/')
        .map(|part| part.parse().expect("a number"));
    let mut next = || parts.next().expect("three numbers");
    (next(), next(), next())
}

/// A picture in the colour of `tile`, of a few pixels.
pub fn picture(tile: Tile) -> Vec<u8> {
    picture_of(tile, 4)
}

/// The same with as many pixels a side.
pub fn picture_of((level, x, y): Tile, side: u32) -> Vec<u8> {
    let mut png = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut png);
    let mut pixels = Vec::new();
    for _ in 0..side * side {
        pixels.extend([level * 8, x * 8, y * 8]);
    }
    let colours = image::ExtendedColorType::Rgb8;
    image::ImageEncoder::write_image(encoder, &pixels, side, side, colours).expect("a picture");
    png
}

fn tiles_of(level: u8) -> impl Iterator<Item = Tile> {
    let side = 1 << level;
    (0..side).flat_map(move |x| (0..side).map(move |y| (level, x, y)))
}

pub fn source() -> TileSource {
    TileSource::try_new(
        "https://tiles.test/{z}/{x}/{y}.png",
        Attribution::new("© nobody"),
    )
    .and_then(|source| source.try_levels(0..=LEVELS - 1))
    .expect("a source")
}

/// What a test shows of its map.
type Dress = Rc<dyn Fn(&Map, TileSource) -> BoxedView>;

/// The widget of an application with a map.
#[derive(Clone, StatefulView)]
pub struct Page {
    camera: MapCamera,
    dress: Dress,
    /// Whether it reads where its map came to rest, and is built again there.
    reads: bool,
    out: Rc<Out>,
}

/// What a test reads of the page.
#[derive(Default)]
struct Out {
    map: RefCell<Option<Map>>,
    rests_at: Cell<Option<MapCamera>>,
}

pub struct PageState(Map);

impl StatefulView for Page {
    type State = PageState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> PageState {
        let map = Map::new(ctx, self.camera);
        self.out.map.replace(Some(map.clone()));
        PageState(map)
    }
}

impl ViewState<Page> for PageState {
    fn build(&self, view: &Page, ctx: &dyn BuildContext) -> impl IntoView {
        if view.reads {
            view.out.rests_at.set(Some(self.0.camera().get(ctx)));
        }
        (view.dress)(&self.0, source())
    }
}

/// A map in a window, and its server.
pub struct World {
    pub t: Tester,
    pub server: ScriptedHttp,
    out: Rc<Out>,
}

/// One picture on the screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TilePicture {
    pub tile: Tile,
    /// Where it lies in the window, whether or not it is turned.
    pub place: Rect,
    /// The part of the picture that lies there, from 0 to 1 on both axes.
    pub part: Rect,
    pub opacity: f64,
    /// How many pixels of the picture are kept a side.
    pub pixels: u32,
}

pub fn point(latitude: f64, longitude: f64) -> GeoPoint {
    GeoPoint::try_new(latitude, longitude).expect("a point")
}

pub fn camera(latitude: f64, longitude: f64, zoom: f64) -> MapCamera {
    MapCamera::at(point(latitude, longitude), Zoom::new(zoom))
}

/// A server with all its tiles.
pub fn server() -> ScriptedHttp {
    let server = ScriptedHttp::new();
    for tile in (0..LEVELS).flat_map(tiles_of) {
        server.respond(address(tile), ScriptedResponse::ok(picture(tile)));
    }
    server
}

/// Holds back every tile of `server`.
pub fn hold_all(server: &ScriptedHttp) {
    for tile in (0..LEVELS).flat_map(tiles_of) {
        server.hold(address(tile));
    }
}

impl World {
    pub fn new(camera: MapCamera) -> Self {
        Self::with(server(), camera, |view| view)
    }

    pub fn with(
        server: ScriptedHttp,
        camera: MapCamera,
        dress: impl Fn(MapView) -> MapView + 'static,
    ) -> Self {
        let window = WindowSpec::new(VIEW, VIEW);
        Self::in_window(server, camera, window, move |map, source| {
            dress(MapView::new(map, source))
        })
    }

    pub fn in_window<V: IntoView>(
        server: ScriptedHttp,
        camera: MapCamera,
        window: WindowSpec,
        shows: impl Fn(&Map, TileSource) -> V + 'static,
    ) -> Self {
        Self::mount(server, camera, window, shows, true)
    }

    /// The same in a page that is not built again as the map moves.
    pub fn in_a_page_that_does_not_look<V: IntoView>(
        server: ScriptedHttp,
        camera: MapCamera,
        window: WindowSpec,
        shows: impl Fn(&Map, TileSource) -> V + 'static,
    ) -> Self {
        Self::mount(server, camera, window, shows, false)
    }

    fn mount<V: IntoView>(
        server: ScriptedHttp,
        camera: MapCamera,
        window: WindowSpec,
        shows: impl Fn(&Map, TileSource) -> V + 'static,
        reads: bool,
    ) -> Self {
        let out = Rc::new(Out::default());
        let page = Page {
            camera,
            reads,
            dress: Rc::new(move |map, source| shows(map, source).into_view().boxed()),
            out: Rc::clone(&out),
        };
        let http = server.handle();
        let window = TestWindow::new(window)
            .capability::<HttpCapability>(move |_: &ProviderContext<'_>| Ok(http.clone()));
        Self {
            t: Tester::mount_in(page, window),
            server,
            out,
        }
    }

    pub fn map(&self) -> Map {
        self.out.map.borrow().clone().expect("a map")
    }

    /// Where the map told last it came to rest.
    pub fn rests_at(&self) -> MapCamera {
        self.out.rests_at.get().expect("a camera")
    }

    /// What was asked for so far, in order.
    pub fn asked(&self) -> Vec<Tile> {
        (self.server.requests().iter())
            .map(|request| tile_of(request.url.as_str()))
            .collect()
    }

    /// Runs frames until `done` says so. The pictures are decoded on threads of their own, so
    /// this waits for them too. `done` is asked after every frame, so it looks and does nothing else
    /// that is wrong to do twice.
    #[track_caller]
    pub fn until(&mut self, what: &str, mut done: impl FnMut(&mut Self) -> bool) {
        let waited = try_eventually(LIMIT, || {
            // Frames follow one another while the application itself has something to do. The pause
            // is for the threads.
            for _ in 0..FRAMES_AT_ONCE {
                if done(self) {
                    return Some(());
                }
                let waits_for_a_thread =
                    (self.unsettled().iter()).all(|cause| cause.cleared_by == ClearedBy::Outside);
                self.t.pump();
                if waits_for_a_thread {
                    break;
                }
            }
            None
        });
        if let Err(never) = waited {
            panic!("{what}: {never}; shown are {:#?}", self.tile_pictures());
        }
    }

    /// Waits until everything a view at rest asks for is here and has come in: nothing is asked for,
    /// decoded, awaited or moving.
    #[track_caller]
    pub fn until_quiet(&mut self) {
        self.until("the map is quiet", Self::is_quiet);
    }

    /// Whether it is so now.
    pub fn is_quiet(&mut self) -> bool {
        self.unsettled().is_empty()
    }

    /// What keeps the application busy now. Runs no frame.
    fn unsettled(&mut self) -> Vec<UnsettledCause> {
        self.t.freeze_at(Duration::ZERO).running().to_vec()
    }

    /// The pictures of the last frame, those on top last.
    pub fn tile_pictures(&mut self) -> Vec<TilePicture> {
        let commands = self.t.frame().shown_commands();
        (commands.iter())
            .filter_map(|shown| {
                let DrawOp::ImageRegion {
                    image,
                    region,
                    paint,
                } = &shown.command.op
                else {
                    return None;
                };
                let region = shown.command.payload(*region);
                let pixels = image.srgb8_pixels().expect("pixels");
                let (wide, high) = (f64::from(image.width()), f64::from(image.height()));
                Some(TilePicture {
                    tile: (pixels[0] / 8, pixels[1] / 8, pixels[2] / 8),
                    place: shown.command.transform.transform_rect(&region.dst),
                    part: Rect::from_ltrb(
                        region.src.left() / wide,
                        region.src.top() / high,
                        region.src.right() / wide,
                        region.src.bottom() / high,
                    ),
                    opacity: paint
                        .as_ref()
                        .map_or(1.0, |paint| f64::from(paint.color.alpha_f32())),
                    pixels: image.width(),
                })
            })
            .collect()
    }

    /// The tiles of the last frame, sorted, each as often as it is drawn.
    pub fn tiles(&mut self) -> Vec<Tile> {
        let mut tiles: Vec<_> = self
            .tile_pictures()
            .iter()
            .map(|tile_picture| tile_picture.tile)
            .collect();
        tiles.sort_unstable();
        tiles
    }
}
