//! Asks for the tiles a map lacks, the most wanted first.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::Duration;

use flui_sdk::images::{
    Http, HttpCapability, HttpError, HttpRequest, HttpUrl, ImageCache, ImageCacheConfig,
    ImageLoadError, ImageLoadErrorKind, ImageRequest, ImageSource, Keep, LoadServices, StatusCode,
};
use flui_sdk::painting::paint::Image;
use flui_sdk::scheduler::{AsyncDriver, Instant, TaskToken, TimerHandle};
use flui_sdk::view::background::{Background, BackgroundCapability, BackgroundError};
use flui_sdk::view::prelude::*;

use crate::cut::{CutTile, cut};
use crate::grid::Tile;
use crate::mvt::{BYTES_AT_MOST, TileFault};
use crate::source::TileSource;
use crate::style::Pick;
use crate::tiles::{Content, Lack, Tiles};

/// How many tiles are asked for at once: what a server of HTTP/1.1 gives one client. More would
/// wait in a line that nobody can change the order of.
const AT_ONCE: usize = 6;

/// How long the thread of the interface cuts shapes at once, where no other thread can.
const CUTS_AT_ONCE: Duration = Duration::from_millis(4);
/// How long a tile waits for room among the work of other threads, and how often.
const WAITS_FOR_ROOM: Duration = Duration::from_millis(50);
const WAITS_AT_MOST: u32 = 200;

/// A tile that is asked for. Dropped, its request is.
struct Asked {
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
pub(crate) enum Wanted {
    Pictures {
        /// Whether twice as many pixels of a tile are kept, and `{r}` is `@2x`
        /// ([`TileSource::is_dense_at`]).
        dense: bool,
    },
    /// Meshes, one for each of these.
    Shapes(Arc<[Pick]>),
}

/// The tiles of one source, those that are here and those on their way.
pub(crate) struct Loader {
    source: TileSource,
    wanted: Wanted,
    timer: TimerHandle,
    /// Nothing where there is no client: a map of what is here, which is nothing.
    means: Option<Means>,
    pub(crate) tiles: RefCell<Tiles>,
    under_way: RefCell<BTreeMap<Tile, Asked>>,
    /// The tiles that are wanted, the most wanted first.
    wishes: RefCell<Vec<Tile>>,
    /// Asks again for what failed.
    again: Cell<Option<TaskToken>>,
    /// Hears that a tile came.
    came: Box<dyn Fn()>,
}

/// What a map's state has to load with, taken from where it is mounted.
#[derive(Clone)]
pub(crate) struct Services {
    http: Option<Http>,
    lanes: LoadServices,
    background: Option<Background>,
    driver: Option<AsyncDriver>,
    pub(crate) timer: TimerHandle,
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
        Some(Self {
            http,
            lanes,
            background,
            driver: ctx.async_driver(),
            timer: ctx.timer()?,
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
        }
    }
}

impl Loader {
    /// Loads the tiles of `source`, makes them into `wanted`, and calls `came` each time one is here.
    pub(crate) fn new(
        source: TileSource,
        wanted: Wanted,
        services: &Services,
        came: impl Fn() + 'static,
    ) -> Rc<Self> {
        let means = services.http.clone().zip(services.driver.clone());
        Rc::new(Self {
            source,
            wanted,
            timer: services.timer.clone(),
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
            wishes: RefCell::default(),
            again: Cell::new(None),
            came: Box::new(came),
        })
    }

    pub(crate) const fn source(&self) -> &TileSource {
        &self.source
    }

    pub(crate) const fn wanted(&self) -> &Wanted {
        &self.wanted
    }

    pub(crate) fn now(&self) -> Instant {
        self.timer.now()
    }

    /// `wishes` are wanted now, the most wanted first, and no others: the requests of those are
    /// dropped.
    pub(crate) fn wish(self: &Rc<Self>, wishes: impl Iterator<Item = Tile>) {
        let mut wanted = self.wishes.take();
        wanted.clear();
        wanted.extend(wishes);
        let dropped: Vec<_> = {
            let mut under_way = self.under_way.borrow_mut();
            let unwanted: Vec<_> = (under_way.keys().copied())
                .filter(|tile| !wanted.contains(tile))
                .collect();
            (unwanted.iter())
                .filter_map(|tile| under_way.remove(tile))
                .collect()
        };
        self.wishes.replace(wanted);
        drop(dropped);
        self.ask();
    }

    /// Asks for the most wanted while there is room for a request.
    fn ask(self: &Rc<Self>) {
        let Some(means) = &self.means else { return };
        let now = self.now();
        let mut later: Option<Instant> = None;
        loop {
            let next = {
                let (under_way, tiles) = (self.under_way.borrow(), self.tiles.borrow());
                if under_way.len() >= AT_ONCE {
                    break;
                }
                later = None;
                self.wishes.borrow().iter().copied().find(|&tile| {
                    let Some(at) = tiles.asks_at(tile, now) else {
                        return false;
                    };
                    if at > now {
                        later = Some(later.map_or(at, |later| later.min(at)));
                        return false;
                    }
                    !under_way.contains_key(&tile)
                })
            };
            let Some(tile) = next else { break };
            let request = self.request(means, tile, now);
            self.under_way
                .borrow_mut()
                .insert(tile, Asked { _request: request });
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
                    (own.tiles.borrow_mut()).lacks(tile, why, now);
                    false
                }
            };
            let done = own.under_way.borrow_mut().remove(&tile);
            drop(done);
            own.ask();
            if came {
                (own.came)();
            }
        }))
    }

    /// Loads `tile` and makes it into what is drawn.
    fn content(
        &self,
        means: &Means,
        tile: Tile,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<Content, Failure>>>> {
        match &self.wanted {
            Wanted::Pictures { dense } => {
                let picture = self.picture(means, tile, *dense);
                Box::pin(async move { Ok(Content::Picture(picture.await?)) })
            }
            Wanted::Shapes(picks) => {
                let address = self.source.address_of(tile, false);
                let shapes = shapes(
                    address,
                    means.http.clone(),
                    means.background.clone(),
                    self.timer.clone(),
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
    timer: TimerHandle,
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
        let since = Cell::new(timer.now());
        let pause = async || {
            if timer.now().saturating_duration_since(since.get()) >= CUTS_AT_ONCE {
                timer.sleep(Duration::from_millis(1)).await;
                since.set(timer.now());
            }
        };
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
