//! Asks for the tiles a map lacks, the most wanted first.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::rc::{Rc, Weak};
use std::sync::Arc;

use flui_sdk::images::{
    Http, HttpCapability, ImageCache, ImageCacheConfig, ImageLoadErrorKind, ImageRequest,
    ImageSource, LoadServices,
};
use flui_sdk::scheduler::{AsyncDriver, Instant, TaskToken, TimerHandle};
use flui_sdk::view::background::BackgroundCapability;
use flui_sdk::view::prelude::*;

use crate::grid::Tile;
use crate::source::TileSource;
use crate::tiles::{Lack, Tiles};

/// How many tiles are asked for at once: what a server of HTTP/1.1 gives one client. More would
/// wait in a line that nobody can change the order of.
const AT_ONCE: usize = 6;

/// A tile that is asked for. Dropped, its request is.
struct Asked {
    _request: TaskToken,
}

/// What a loader works with.
struct Means {
    http: Http,
    services: LoadServices,
    driver: AsyncDriver,
    /// Loads and decodes, and keeps nothing: the tiles are kept by [`Tiles`], which knows what is
    /// shown.
    pictures: ImageCache,
}

/// The tiles of one source, those that are here and those on their way.
pub(crate) struct Loader {
    source: TileSource,
    /// Whether twice as many pixels of a tile are kept, and `{r}` is `@2x`
    /// ([`TileSource::is_dense_at`]).
    dense: bool,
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
    driver: Option<AsyncDriver>,
    pub(crate) timer: TimerHandle,
}

impl Services {
    /// `None` without a clock: there is no frame to show a tile in.
    pub(crate) fn of(ctx: &dyn LifecycleContext) -> Option<Self> {
        let mut lanes = LoadServices::new();
        match ctx.capability::<BackgroundCapability>() {
            Ok(background) => lanes = lanes.lanes(Arc::clone(background.executor())),
            Err(why) => {
                tracing::debug!(%why, "a map decodes its tiles on the thread of the interface");
            }
        }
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
            timer: driver.timer(),
            driver: Some(driver),
        }
    }
}

impl Loader {
    /// Loads the tiles of `source`, and calls `came` each time one is here.
    pub(crate) fn new(
        source: TileSource,
        dense: bool,
        services: &Services,
        came: impl Fn() + 'static,
    ) -> Rc<Self> {
        let means = services.http.clone().zip(services.driver.clone());
        Rc::new(Self {
            source,
            dense,
            timer: services.timer.clone(),
            means: means.map(|(http, driver)| Means {
                http,
                services: services.lanes.clone(),
                driver,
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

    pub(crate) const fn is_dense(&self) -> bool {
        self.dense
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
        let address = self.source.address_of(tile, self.dense);
        // What the server lets be kept is, and shown before it is asked about (ADR-0612): that is
        // what the word of a network image says already.
        // A server may send more pixels than a tile has: what is kept is counted by the tile.
        let most = u32::from(self.source.pixels(self.dense));
        let load = means.pictures.load(
            &ImageSource::network(address, &means.http),
            &ImageRequest::new(move |(wide, high)| (wide.min(most), high.min(most))),
            &means.services,
        );
        let own: Weak<Self> = Rc::downgrade(self);
        means.driver.spawn_local(Box::pin(async move {
            let answer = load.await;
            let Some(own) = own.upgrade() else { return };
            let now = own.now();
            let came = match answer {
                Ok(image) => {
                    (own.tiles.borrow_mut()).keep(tile, image.pixels, asked, now);
                    true
                }
                Err(error) => {
                    tracing::debug!(%error, ?tile, "a tile did not come");
                    (own.tiles.borrow_mut()).lacks(tile, why(error.kind()), now);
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

/// What a failed load says of its tile.
fn why(error: &ImageLoadErrorKind) -> Lack {
    match error {
        ImageLoadErrorKind::HttpStatus(status) => match status.as_u16() {
            404 | 410 => Lack::None,
            429 | 503 => Lack::TooMuch,
            _ => Lack::Failed,
        },
        ImageLoadErrorKind::NotFound => Lack::None,
        _ => Lack::Failed,
    }
}
