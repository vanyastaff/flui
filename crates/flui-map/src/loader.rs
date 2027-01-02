//! Asks for the tiles a map lacks, the most wanted first.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::Duration;

use flui_sdk::foundation::memory::{MemoryPressureLevel, ReclaimMemory};
use flui_sdk::images::{
    Http, HttpCapability, HttpError, HttpRequest, HttpUrl, ImageCache, ImageCacheConfig,
    ImageLoadError, ImageLoadErrorKind, ImageRequest, ImageSource, Keep, LoadServices, StatusCode,
};
use flui_sdk::painting::paint::Image;
use flui_sdk::platform::capability::RuntimeCachesCapability;
use flui_sdk::scheduler::{AsyncDriver, Instant, TaskToken, TimerHandle};
use flui_sdk::view::background::{Background, BackgroundCapability, BackgroundError};
use flui_sdk::view::prelude::*;

use crate::cut::{CutTile, cut};
use crate::grid::Tile;
use crate::mvt::{BYTES_AT_MOST, TileFault};
use crate::source::TileSource;
use crate::style::Pick;
use crate::tiles::{Content, KEEPS, Lack, Tiles};
use crate::turns::Turns;

/// How many tiles are asked for at once: what a server of HTTP/1.1 gives one client. More would
/// wait in a line that nobody can change the order of.
const AT_ONCE: usize = 6;

/// How long a tile waits for room among the work of other threads, and how often.
const WAITS_FOR_ROOM: Duration = Duration::from_millis(50);
const WAITS_AT_MOST: u32 = 200;

/// A tile that is asked for. Dropped, its request is.
struct TileRequest {
    _request: TaskToken,
}

/// What a loader works with.
struct Means {
    http: Http,
    services: LoadServices,
    driver: AsyncDriver,
    background: Option<Background>,
    /// Loads and decodes, and keeps nothing: the tiles are kept by [`Tiles`], which knows what is
    /// shown.
    pictures: ImageCache,
}

/// What the tiles of a server are made into.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum TileFormat {
    Pictures {
        /// Whether twice as many pixels of a tile are kept, and `{r}` is `@2x`
        /// ([`TileSource::is_dense_at`]).
        dense: bool,
    },
    /// Meshes, one for each of these.
    Shapes(Arc<[Pick]>),
}

/// The tiles of every map of one UI runtime: two views of the same tiles have one [`Loader`]. The runtime trims it as
/// the system runs short of memory.
pub(crate) struct Depot {
    /// Those no view shows in the order they were left, the last one last.
    loaders: RefCell<Vec<Rc<Loader>>>,
    /// The most bytes the tiles of one source take, unless what is shown of them takes more.
    keeps: usize,
}

impl Default for Depot {
    fn default() -> Self {
        Self {
            loaders: RefCell::default(),
            keeps: KEEPS,
        }
    }
}

impl Depot {
    /// A view of the tiles of `source` made into `format`, which calls `came` each time one is
    /// here.
    pub(crate) fn view(
        self: &Rc<Self>,
        source: &TileSource,
        format: TileFormat,
        services: &Services,
        came: impl Fn() + 'static,
    ) -> Viewer {
        let mut loaders = self.loaders.borrow_mut();
        let there = (loaders.iter())
            .find(|there| there.source.has_the_tiles_of(source) && there.format == format)
            .cloned();
        let loader = there.unwrap_or_else(|| {
            let loader = Rc::new(Loader::new(source.clone(), format, services));
            loaders.push(Rc::clone(&loader));
            loader
        });
        drop(loaders);
        let id = loader.ids.get();
        loader.ids.set(id + 1);
        loader.watches.borrow_mut().push(Watch {
            id,
            came: Rc::new(came),
            wishes: Vec::new(),
            stays: Vec::new(),
            budget: 0,
        });
        Viewer {
            id,
            loader,
            depot: Rc::downgrade(self),
        }
    }

    /// The tiles that no view shows stay in what the others leave free, those left last first: who goes back to a page
    /// finds its map there.
    fn trim_those_at_rest(&self) {
        let (seen, at_rest): (Vec<_>, Vec<_>) =
            (self.loaders.borrow().iter().cloned()).partition(|it| !it.watches.borrow().is_empty());
        if at_rest.is_empty() {
            return;
        }
        let bytes =
            |of: &[Rc<Loader>]| -> usize { of.iter().map(|it| it.tiles.borrow().bytes()).sum() };
        let mut free = self.keeps.saturating_sub(bytes(&seen));
        for loader in at_rest.iter().rev() {
            loader.trim(free);
            free -= loader.tiles.borrow().bytes().min(free);
        }
        drop((seen, at_rest));
        self.forget_the_empty();
    }

    /// Lets go of the sources that no view shows and nothing is here of.
    fn forget_the_empty(&self) {
        let gone: Vec<_> = {
            let mut loaders = self.loaders.borrow_mut();
            let is_over = |it: &mut Rc<Loader>| {
                it.watches.borrow().is_empty() && it.tiles.borrow().bytes() == 0
            };
            loaders.extract_if(.., is_over).collect()
        };
        drop(gone);
    }

    /// The last view of `loader` went.
    fn left(&self, loader: &Rc<Loader>) {
        let mut loaders = self.loaders.borrow_mut();
        if let Some(at) = loaders.iter().position(|it| Rc::ptr_eq(it, loader)) {
            loaders[at..].rotate_left(1);
        }
    }
}

impl ReclaimMemory for Depot {
    /// All goes but what a view shows or is about to: the rest is asked for again, and is on the disk where the server
    /// lets it be kept there.
    fn reclaim(&self, _level: MemoryPressureLevel) {
        let loaders = self.loaders.borrow().clone();
        for loader in &loaders {
            loader.trim(0);
        }
        drop(loaders);
        self.forget_the_empty();
    }
}

/// A view of the tiles of a [`Loader`]. Dropped, it wants none.
pub(crate) struct Viewer {
    id: u64,
    loader: Rc<Loader>,
    depot: Weak<Depot>,
}

impl Viewer {
    pub(crate) fn source(&self) -> &TileSource {
        &self.loader.source
    }

    pub(crate) fn format(&self) -> &TileFormat {
        &self.loader.format
    }

    pub(crate) fn tiles(&self) -> &RefCell<Tiles> {
        &self.loader.tiles
    }

    pub(crate) fn now(&self) -> Instant {
        self.loader.now()
    }

    /// `wishes` are wanted here now, the most wanted first, and no others: the requests of those that no other view
    /// wants either are dropped.
    pub(crate) fn wish(&self, wishes: impl Iterator<Item = Tile>) {
        self.loader.with(self.id, |own| {
            own.wishes.clear();
            own.wishes.extend(wishes);
        });
        self.loader.wishes_changed();
    }

    /// This view shows or wants `stays` now, and has room for `budget` bytes. What no view does goes, those seen
    /// longest ago first, until the rest is within the room of all of them.
    pub(crate) fn look(&self, stays: impl Iterator<Item = Tile>, budget: usize) {
        self.loader.with(self.id, |own| {
            own.stays.clear();
            own.stays.extend(stays);
            own.budget = budget;
        });
        self.trim();
    }

    /// Sends away what no view shows or wants until the rest is within the room of those there are.
    fn trim(&self) {
        let Some(depot) = self.depot.upgrade() else {
            return self.loader.trim(self.loader.room().min(KEEPS));
        };
        self.loader.trim(self.loader.room().min(depot.keeps));
        depot.trim_those_at_rest();
    }
}

impl Drop for Viewer {
    fn drop(&mut self) {
        let own = {
            let mut watches = self.loader.watches.borrow_mut();
            let at = watches.iter().position(|watch| watch.id == self.id);
            at.map(|at| watches.remove(at))
        };
        drop(own);
        self.loader.wishes_changed();
        if self.loader.watches.borrow().is_empty() {
            if let Some(depot) = self.depot.upgrade() {
                depot.left(&self.loader);
                depot.trim_those_at_rest();
            }
        } else {
            self.trim();
        }
    }
}

/// What one view has to do with the tiles.
struct Watch {
    id: u64,
    /// Hears that a tile came.
    came: Rc<dyn Fn()>,
    /// The tiles that are wanted, the most wanted first.
    wishes: Vec<Tile>,
    /// Those that are shown or wanted, which are not sent away.
    stays: Vec<Tile>,
    budget: usize,
}

/// The tiles of one source, those that are here and those on their way.
pub(crate) struct Loader {
    source: TileSource,
    format: TileFormat,
    timer: TimerHandle,
    turns: Rc<Turns>,
    /// Nothing where there is no client: a map of what is here, which is nothing.
    means: Option<Means>,
    tiles: RefCell<Tiles>,
    under_way: RefCell<BTreeMap<Tile, TileRequest>>,
    /// The views of them.
    watches: RefCell<Vec<Watch>>,
    /// What the next view is told apart by.
    ids: Cell<u64>,
    /// Asks again for what failed.
    again: Cell<Option<TaskToken>>,
}

/// What a map's state has to load with, taken from where it is mounted.
#[derive(Clone)]
pub(crate) struct Services {
    http: Option<Http>,
    lanes: LoadServices,
    background: Option<Background>,
    driver: Option<AsyncDriver>,
    pub(crate) timer: TimerHandle,
    pub(crate) depot: Rc<Depot>,
}

impl Services {
    /// `None` without a clock: there is no frame to show a tile in.
    pub(crate) fn of(ctx: &dyn LifecycleContext) -> Option<Self> {
        let mut lanes = LoadServices::new();
        let background = match ctx.capability::<BackgroundCapability>() {
            Ok(background) => {
                lanes = lanes.lanes(Arc::clone(background.executor()));
                Some(background)
            }
            Err(why) => {
                tracing::debug!(%why, "a map decodes its tiles on the thread of the interface");
                None
            }
        };
        let http = match ctx.capability::<HttpCapability>() {
            Ok(http) => Some(http),
            Err(why) => {
                tracing::warn!(%why, "a map has no HTTP client and shows no tiles");
                None
            }
        };
        let depot = match ctx.capability::<RuntimeCachesCapability>() {
            Ok(caches) => caches.get(),
            Err(why) => {
                tracing::debug!(%why, "a map shares its tiles with no other");
                Rc::default()
            }
        };
        Some(Self {
            http,
            lanes,
            background,
            driver: ctx.async_driver(),
            timer: ctx.timer()?,
            depot,
        })
    }
}

#[cfg(test)]
impl Services {
    /// Those of an application without an HTTP client.
    pub(crate) fn without_http(driver: AsyncDriver) -> Self {
        Self {
            http: None,
            lanes: LoadServices::new(),
            background: None,
            timer: driver.timer(),
            driver: Some(driver),
            depot: Rc::default(),
        }
    }
}

impl Loader {
    /// Loads with the services of the runtime, which are the same for each of its windows.
    fn new(source: TileSource, format: TileFormat, services: &Services) -> Self {
        let means = services.http.clone().zip(services.driver.clone());
        Self {
            source,
            format,
            timer: services.timer.clone(),
            turns: Rc::default(),
            means: means.map(|(http, driver)| Means {
                http,
                services: services.lanes.clone(),
                driver,
                background: services.background.clone(),
                pictures: ImageCache::new(
                    ImageCacheConfig::default()
                        .budget(0)
                        .decode_threads(const { NonZeroUsize::new(2).unwrap() }),
                ),
            }),
            tiles: RefCell::default(),
            under_way: RefCell::default(),
            watches: RefCell::default(),
            ids: Cell::default(),
            again: Cell::new(None),
        }
    }

    fn now(&self) -> Instant {
        self.timer.now()
    }

    fn with(&self, id: u64, change: impl FnOnce(&mut Watch)) {
        let mut watches = self.watches.borrow_mut();
        if let Some(own) = watches.iter_mut().find(|watch| watch.id == id) {
            change(own);
        }
    }

    /// How many bytes the views have room for together.
    fn room(&self) -> usize {
        (self.watches.borrow().iter())
            .fold(0_usize, |room, watch| room.saturating_add(watch.budget))
    }

    /// Sends away what no view shows or wants, until the rest is within `room` bytes.
    fn trim(&self, room: usize) {
        let watches = self.watches.borrow();
        let stays = watches.iter().flat_map(|watch| &watch.stays).copied();
        self.tiles.borrow_mut().look(stays, room);
    }

    /// Drops the requests nobody wants the tile of any more, and asks for what is wanted.
    fn wishes_changed(self: &Rc<Self>) {
        let dropped: Vec<_> = {
            let watches = self.watches.borrow();
            let is_wanted = |tile: &Tile| watches.iter().any(|watch| watch.wishes.contains(tile));
            let mut under_way = self.under_way.borrow_mut();
            (under_way.extract_if(.., |tile, _| !is_wanted(tile))).collect()
        };
        drop(dropped);
        self.ask();
    }

    /// The most wanted tile that may be asked for now. The views take turns: each one's most wanted, then each one's
    /// second. `later` is when one may be that may not now.
    fn next(&self, now: Instant, later: &mut Option<Instant>) -> Option<Tile> {
        let (watches, under_way) = (self.watches.borrow(), self.under_way.borrow());
        let tiles = self.tiles.borrow();
        let most = watches.iter().map(|watch| watch.wishes.len()).max()?;
        *later = None;
        let by_turns = (0..most)
            .flat_map(|rank| (watches.iter()).filter_map(move |watch| watch.wishes.get(rank)));
        by_turns.copied().find(|&tile| {
            let Some(at) = tiles.asks_at(tile, now) else {
                return false;
            };
            if at > now {
                *later = Some(later.map_or(at, |later| later.min(at)));
                return false;
            }
            !under_way.contains_key(&tile)
        })
    }

    /// Asks for the most wanted while there is room for a request.
    fn ask(self: &Rc<Self>) {
        let Some(means) = &self.means else { return };
        let now = self.now();
        let mut later: Option<Instant> = None;
        while self.under_way.borrow().len() < AT_ONCE {
            let Some(tile) = self.next(now, &mut later) else {
                break;
            };
            let request = self.request(means, tile, now);
            self.under_way
                .borrow_mut()
                .insert(tile, TileRequest { _request: request });
        }
        self.ask_again(means, later, now);
    }

    fn request(self: &Rc<Self>, means: &Means, tile: Tile, asked: Instant) -> TaskToken {
        let content = self.content(means, tile);
        let own: Weak<Self> = Rc::downgrade(self);
        means.driver.spawn_local(Box::pin(async move {
            let answer = content.await;
            let Some(own) = own.upgrade() else { return };
            let now = own.now();
            let came = match answer {
                Ok(content) => {
                    (own.tiles.borrow_mut()).keep(tile, content, asked, now);
                    true
                }
                Err(failure) => {
                    let why = failure.why();
                    tracing::debug!(%failure, ?tile, "a tile did not come");
                    (own.tiles.borrow_mut()).record_missing(tile, why, now);
                    false
                }
            };
            let done = own.under_way.borrow_mut().remove(&tile);
            drop(done);
            own.ask();
            if came {
                let hears: Vec<_> = (own.watches.borrow().iter())
                    .map(|watch| Rc::clone(&watch.came))
                    .collect();
                for came in hears {
                    came();
                }
            }
        }))
    }

    /// Loads `tile` and makes it into what is drawn.
    fn content(
        &self,
        means: &Means,
        tile: Tile,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<Content, Failure>>>> {
        match &self.format {
            TileFormat::Pictures { dense } => {
                let picture = self.picture(means, tile, *dense);
                Box::pin(async move { Ok(Content::Picture(picture.await?)) })
            }
            TileFormat::Shapes(picks) => {
                let address = self.source.address_of(tile, false);
                let shapes = shapes(
                    address,
                    means.http.clone(),
                    means.background.clone(),
                    (self.timer.clone(), Rc::clone(&self.turns)),
                    Arc::clone(picks),
                );
                Box::pin(async move { Ok(Content::Shapes(shapes.await?)) })
            }
        }
    }

    fn picture(
        &self,
        means: &Means,
        tile: Tile,
        dense: bool,
    ) -> impl Future<Output = Result<Image, Failure>> + use<> {
        let address = self.source.address_of(tile, dense);
        // What the server lets be kept is, and shown before it is asked about (ADR-0612): that is
        // what the word of a network image says already.
        // A server may send more pixels than a tile has: what is kept is counted by the tile.
        let most = u32::from(self.source.pixels(dense));
        let load = means.pictures.load(
            &ImageSource::network(address, &means.http),
            &ImageRequest::new(move |(wide, high)| (wide.min(most), high.min(most))),
            &means.services,
        );
        async move { Ok(load.await?.pixels) }
    }

    /// Asks again at `later`.
    fn ask_again(self: &Rc<Self>, means: &Means, later: Option<Instant>, now: Instant) {
        let again = later.map(|later| {
            let sleep = self.timer.sleep(later.saturating_duration_since(now));
            let own = Rc::downgrade(self);
            means.driver.spawn_local(Box::pin(async move {
                sleep.await;
                if let Some(own) = own.upgrade() {
                    own.ask();
                }
            }))
        });
        drop(self.again.replace(again));
    }
}

/// Loads a tile of shapes and cuts it: on another thread, or here piece by piece where there is none.
async fn shapes(
    address: String,
    http: Http,
    background: Option<Background>,
    (timer, turns): (TimerHandle, Rc<Turns>),
    picks: Arc<[Pick]>,
) -> Result<CutTile, Failure> {
    let request = HttpRequest::get(HttpUrl::try_new(&address)?)
        .keep(Keep::OldFirst)
        .body_limit(BYTES_AT_MOST as u64);
    let answer = http.send(request).await?;
    let status = answer.status();
    if !(200..300).contains(&status.as_u16()) {
        return Err(Failure::Status(status));
    }
    let bytes: Arc<[u8]> = answer.into_body().into_bytes().await?.into();
    // A browser has the one thread, which draws as well.
    let Some(background) = background.filter(|_| cfg!(not(target_family = "wasm"))) else {
        let pause = async || {
            while let Some(wait) = turns.wait(timer.now()) {
                timer.sleep(wait).await;
            }
        };
        // What is read before the first pause is no part of another tile's turn.
        pause().await;
        return Ok(cut(&bytes, &picks, pause).await?);
    };
    for _ in 0..WAITS_AT_MOST {
        let (bytes, picks) = (Arc::clone(&bytes), Arc::clone(&picks));
        let work = background.compute(move || at_once(cut(&bytes, &picks, async || {})));
        match work.into_future().await {
            Ok(tile) => return Ok(tile?),
            Err(BackgroundError::Refused(_)) => timer.sleep(WAITS_FOR_ROOM).await,
            Err(why) => return Err(why.into()),
        }
    }
    Err(Failure::NoRoom)
}

/// What `work` comes to, which waits for nothing.
pub(crate) fn at_once<T>(work: impl Future<Output = T>) -> T {
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    match std::pin::pin!(work).poll(&mut context) {
        std::task::Poll::Ready(done) => done,
        std::task::Poll::Pending => unreachable!("BUG: a pause that is over at once was not"),
    }
}

/// Why there is nothing to draw of a tile.
#[derive(Debug, thiserror::Error)]
enum Failure {
    #[error(transparent)]
    Picture(#[from] ImageLoadError),
    #[error(transparent)]
    Http(#[from] HttpError),
    #[error("the server answered {}", .0.as_u16())]
    Status(StatusCode),
    #[error(transparent)]
    Tile(#[from] TileFault),
    #[error(transparent)]
    Work(#[from] BackgroundError),
    #[error("the other threads had no room for it")]
    NoRoom,
}

impl Failure {
    /// What it says of its tile.
    fn why(&self) -> Lack {
        let status = match self {
            Self::Status(status) => *status,
            Self::Picture(error) => match error.kind() {
                ImageLoadErrorKind::HttpStatus(status) => *status,
                ImageLoadErrorKind::NotFound => return Lack::None,
                _ => return Lack::Failed,
            },
            _ => return Lack::Failed,
        };
        match status.as_u16() {
            404 | 410 => Lack::None,
            429 | 503 => Lack::TooMuch,
            _ => Lack::Failed,
        }
    }
}

#[cfg(test)]
mod tests {
    use flui_scheduler::{OwnerFrame, SchedulerBuilder};

    use super::*;
    use crate::source::Attribution;

    /// What a picture of these tests takes.
    const PICTURE: usize = 16;
    const PICTURES: TileFormat = TileFormat::Pictures { dense: false };

    fn tile(x: u32) -> Tile {
        Tile { level: 5, x, y: 0 }
    }

    fn source(name: &str) -> TileSource {
        let address = format!("https://{name}.test/{{z}}/{{x}}/{{y}}.png");
        TileSource::try_new(&address, Attribution::new("© nobody")).expect("a source")
    }

    /// The tiles of a runtime that keeps `pictures` at most.
    struct Lab {
        depot: Rc<Depot>,
        services: Services,
        _owner: OwnerFrame,
    }

    impl Lab {
        fn new(pictures: usize) -> Self {
            let scheduler = SchedulerBuilder::new().build();
            let owner = OwnerFrame::try_new(&scheduler).expect("a fresh owner");
            Self {
                depot: Rc::new(Depot {
                    loaders: RefCell::default(),
                    keeps: pictures * PICTURE,
                }),
                services: Services::without_http(owner.async_driver()),
                _owner: owner,
            }
        }

        fn view(&self, name: &str) -> Viewer {
            (self.depot).view(&source(name), PICTURES, &self.services, || {})
        }
    }

    fn comes(view: &Viewer, tiles: impl IntoIterator<Item = u32>) {
        let now = view.now();
        for x in tiles {
            let picture = Image::from_rgba8(2, 2, vec![255; PICTURE]);
            (view.tiles().borrow_mut()).keep(tile(x), picture, now, now);
        }
    }

    fn shows(view: &Viewer, tiles: impl IntoIterator<Item = u32>, room: usize) {
        view.look(tiles.into_iter().map(tile), room * PICTURE);
    }

    fn has(view: &Viewer) -> Vec<u32> {
        let tiles = view.tiles().borrow();
        (0..32)
            .filter(|&x| tiles.content(tile(x)).is_some())
            .collect()
    }

    /// Red-check: one view is served before the other.
    /// ```diff
    /// src/loader.rs
    /// -        let by_turns = (0..most)
    /// -            .flat_map(|rank| (watches.iter()).filter_map(move |watch| watch.wishes.get(rank)));
    /// +        let _ = most;
    /// +        let by_turns = watches.iter().flat_map(|watch| &watch.wishes);
    /// ```
    #[test]
    fn views_of_two_places_take_turns() {
        let lab = Lab::new(100);
        let (left, right) = (lab.view("one"), lab.view("one"));
        left.wish([1, 2, 3].map(tile).into_iter());
        right.wish([11, 2].map(tile).into_iter());
        let mut order = Vec::new();
        while let Some(next) = left.loader.next(left.now(), &mut None) {
            order.push(next.x);
            comes(&left, [next.x]);
        }
        assert_eq!(order, [1, 11, 2, 3]);
    }

    /// Red-check: a view that goes leaves what it had room for.
    /// ```diff
    /// src/loader.rs
    /// -        } else {
    /// -            self.trim();
    /// -        }
    /// +        }
    /// ```
    #[test]
    fn a_view_that_goes_takes_its_room_along() {
        let lab = Lab::new(100);
        let (large, small) = (lab.view("one"), lab.view("one"));
        shows(&large, [2, 3], 8);
        shows(&small, [0, 1], 4);
        comes(&large, 0..12);
        shows(&large, [2, 3], 8);
        assert_eq!(has(&small).len(), 12, "the room of both");
        drop(large);
        let left = has(&small);
        assert_eq!(left.len(), 4);
        assert!(left.starts_with(&[0, 1]), "{left:?}");
    }

    /// Red-check: only what was left last is kept.
    /// ```diff
    /// src/loader.rs
    /// -            loader.trim(free);
    /// +            loader.trim(std::mem::take(&mut free));
    /// ```
    #[test]
    fn a_page_of_two_sources_comes_back_with_both() {
        let lab = Lab::new(6);
        let (map, over) = (lab.view("one"), lab.view("two"));
        comes(&map, 0..2);
        comes(&over, 0..2);
        shows(&map, 0..2, 6);
        shows(&over, 0..2, 6);
        drop(map);
        drop(over);
        let (map, over) = (lab.view("one"), lab.view("two"));
        assert_eq!((has(&map), has(&over)), (vec![0, 1], vec![0, 1]));
    }

    /// What nobody shows makes room for what is shown, that which was left first before the other.
    ///
    /// Red-check: the sources are counted each for itself.
    /// ```diff
    /// src/loader.rs
    /// -        let mut free = self.keeps.saturating_sub(bytes(&seen));
    /// +        let mut free = self.keeps + bytes(&seen);
    /// ```
    #[test]
    fn a_source_that_was_left_makes_room() {
        let lab = Lab::new(6);
        for name in ["one", "two"] {
            let view = lab.view(name);
            comes(&view, 0..3);
            shows(&view, 0..3, 6);
        }
        let now = lab.view("three");
        comes(&now, 0..3);
        shows(&now, 0..3, 6);
        assert_eq!(has(&lab.view("two")), [0, 1, 2]);
        assert_eq!(has(&lab.view("one")), [0; 0]);
    }

    /// Red-check: only the maps on the screen hear of it.
    /// ```diff
    /// src/loader.rs
    /// -        for loader in &loaders {
    /// +        for loader in loaders.iter().filter(|it| !it.watches.borrow().is_empty()) {
    /// ```
    #[test]
    fn a_map_nobody_shows_is_given_back_whole() {
        let lab = Lab::new(6);
        let view = lab.view("one");
        comes(&view, 0..3);
        shows(&view, 0..3, 6);
        drop(view);
        lab.depot.reclaim(MemoryPressureLevel::Moderate);
        assert_eq!(lab.depot.loaders.borrow().len(), 0);
    }
}
