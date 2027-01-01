//! The map an application holds, and tells where to look.

use std::cell::Cell;
use std::fmt;
use std::rc::Rc;

use flui_sdk::foundation::Subscription;
use flui_sdk::geometry::{EdgeInsets, Size};
use flui_sdk::view::prelude::*;
use flui_sdk::view::{SignalWriteExt, WriterSource};
use flui_sdk::widgets::scene::{SceneController, SceneRoute};

use crate::camera::{MapCamera, Zoom, ZoomRange};
use crate::flight::Flight;
use crate::geo::GeoBounds;
use crate::rules::{MapRules, Place};

/// A map: where it is looked at, whoever shows it.
///
/// The state of a widget holds it, and a [`MapView`](crate::MapView) shows it. A finger moves it
/// and so does the application, and both read where it is.
///
/// ```
/// use flui_map::{Attribution, GeoPoint, Map, MapCamera, MapView, TileSource, Zoom};
/// use flui_sdk::view::prelude::*;
///
/// #[derive(Clone, StatefulView)]
/// struct Shops(TileSource);
///
/// struct ShopsState(Map);
///
/// impl StatefulView for Shops {
///     type State = ShopsState;
///
///     fn create_state(&self, ctx: &dyn LifecycleContext) -> ShopsState {
///         let moscow = GeoPoint::try_new(55.7522, 37.6156).unwrap_or_default();
///         ShopsState(Map::new(ctx, MapCamera::at(moscow, Zoom::new(12.0))))
///     }
/// }
///
/// impl ViewState<Shops> for ShopsState {
///     fn build(&self, view: &Shops, _: &dyn BuildContext) -> impl IntoView {
///         MapView::new(&self.0, view.0.clone())
///     }
/// }
/// ```
#[derive(Clone)]
pub struct Map(Rc<Shared>);

struct Shared {
    scene: SceneController<Place>,
    /// How a view shows it: the last one that was laid out.
    seen: Cell<MoveContext>,
    camera: Signal<MapCamera>,
    live_camera: Signal<MapCamera>,
    writer: WriterSource,
    heard: Cell<Option<Subscription>>,
}

/// What a map has to know of its view to go somewhere.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct MoveContext {
    pub(crate) rules: MapRules,
    /// The person asked for less motion: the map is there at once.
    pub(crate) is_still: bool,
}

impl MoveContext {
    /// Before a view has shown it.
    const BY_NOBODY: Self = Self {
        rules: MapRules {
            zooms: ZoomRange {
                least: Zoom::LEAST,
                greatest: Zoom::GREATEST,
            },
            view: Size::ZERO,
        },
        is_still: true,
    };
}

impl fmt::Debug for Map {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Map")
            .field("place", &self.0.scene.place())
            .finish_non_exhaustive()
    }
}

impl Map {
    /// A map that is looked at by `camera`, for the state that `ctx` creates.
    #[must_use]
    pub fn new(ctx: &dyn LifecycleContext, camera: MapCamera) -> Self {
        let shared = Rc::new(Shared {
            scene: SceneController::new(Place::At(camera)),
            seen: Cell::new(MoveContext::BY_NOBODY),
            camera: ctx.signal(camera),
            live_camera: ctx.signal(camera),
            writer: ctx.writer_source(),
            heard: Cell::new(None),
        });
        let own = Rc::downgrade(&shared);
        let heard = shared.scene.animation().listen(Rc::new(move || {
            if let Some(own) = own.upgrade() {
                own.tell();
            }
        }));
        shared.heard.set(Some(heard));
        Self(shared)
    }

    /// Goes to `camera`, out and in again where it is far, the shorter way round the earth. A
    /// press of the person ends the way where it is, and so does [`Self::stop`]; a view that gets
    /// another size does not. A map that nobody shows is there at once, and so is one shown to who
    /// asked for less motion.
    pub fn go_to(&self, camera: MapCamera) {
        self.go(Place::At(camera));
    }

    /// Goes to where all of `bounds` is seen, as near as it is, with `insets` left free at the
    /// edges of the view. It is seen so in a view of any size, until the map is moved.
    pub fn show(&self, bounds: GeoBounds, insets: EdgeInsets) {
        self.go(Place::Showing {
            bounds,
            insets,
            turned_as: self.0.now(),
        });
    }

    /// Is at `camera` at once.
    pub fn jump_to(&self, camera: MapCamera) {
        self.0.scene.set_place(Place::At(camera));
    }

    /// Stays where it is, on its way somewhere or after a finger let it go.
    pub fn stop(&self) {
        self.0.scene.stop();
    }

    /// Where the map came to rest last.
    #[must_use]
    pub fn camera(&self) -> Signal<MapCamera> {
        self.0.camera
    }

    /// Where the map is, told at each frame of a move. What reads it is built at each frame.
    #[must_use]
    pub fn live_camera(&self) -> Signal<MapCamera> {
        self.0.live_camera
    }

    fn go(&self, to: Place) {
        let shared = Rc::clone(&self.0);
        self.0.scene.go(move |from, view| {
            let seen = shared.seen.get();
            let flight = Flight::new(seen.rules.camera(from), seen.rules.camera(to), view);
            let lasts = if seen.is_still {
                std::time::Duration::ZERO
            } else {
                flight.lasts()
            };
            SceneRoute::new(lasts, move |share| {
                if share >= 1.0 {
                    to
                } else {
                    Place::At(flight.at(share))
                }
            })
        });
    }

    pub(crate) fn scene(&self) -> &SceneController<Place> {
        &self.0.scene
    }

    /// A view shows the map so. Whether that is another way than before; [`Self::tell`] is owed
    /// then, once the frame is over.
    pub(crate) fn seen(&self, seen: MoveContext) -> bool {
        self.0.seen.replace(seen) != seen
    }

    /// Tells where the map is, if that is news.
    pub(crate) fn tell(&self) {
        self.0.tell();
    }

    pub(crate) fn is(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Shared {
    fn now(&self) -> MapCamera {
        self.seen.get().rules.camera(self.scene.place())
    }

    fn tell(&self) {
        let (camera, moves) = (self.now(), self.scene.is_moving());
        let (rests, live) = (self.camera, self.live_camera);
        // Signals whose widget is off the tree take nothing.
        self.writer.write(|ctx| {
            let _ = live.set_if_changed(ctx, camera);
            if !moves {
                let _ = rests.set_if_changed(ctx, camera);
            }
        });
    }
}
