//! Where the frames of a window show its native views, between the thread that presents them and
//! the window's own.

use flui_foundation::NativeViewId;
use flui_foundation::sync::CrossThreadMutex;

use super::{NativeViewLayer, NativeViewPlacement, NativeViewsOfFrame};

/// The places of a window's native views, held by the window and by its
/// [`SurfaceTarget`](crate::SurfaceTarget), whose three calls it answers: the same on every host.
#[derive(Debug)]
pub struct NativeViewPlaces {
    layer: NativeViewLayer,
    state: CrossThreadMutex<State>,
}

#[derive(Debug, Default)]
struct State {
    /// The window has a view, so its surface keeps alpha.
    holds_views: bool,
    /// The frame that is drawn, or on its way to the screen.
    announced: Option<FramePlaces>,
    /// The frame on the screen.
    seen: FramePlaces,
}

/// Where a frame shows the native views ([`NativeViewPlaces::seen`]).
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct FramePlaces {
    /// The views it shows, back to front.
    pub placed: Vec<NativeViewPlacement>,
    /// Whether its surface shows nothing of what is under it.
    pub is_opaque: bool,
}

impl FramePlaces {
    /// Where it shows `view`.
    #[must_use]
    pub fn of(&self, view: NativeViewId) -> Option<&NativeViewPlacement> {
        self.placed.iter().find(|placed| placed.view == view)
    }
}

impl NativeViewPlaces {
    /// The places of a window that has no view yet, under a surface as `layer` says.
    #[must_use]
    pub fn new(layer: NativeViewLayer) -> Self {
        Self {
            layer,
            state: CrossThreadMutex::default(),
        }
    }

    /// The window has a view from now on, or none.
    pub fn hold_views(&self, holds_views: bool) {
        self.state.lock().holds_views = holds_views;
    }

    /// The answer of [`SurfaceTarget::native_view_layer`](crate::SurfaceTarget::native_view_layer).
    #[must_use]
    pub fn layer(&self) -> Option<NativeViewLayer> {
        self.state.lock().holds_views.then_some(self.layer)
    }

    /// Takes [`SurfaceTarget::native_views_of_frame`](crate::SurfaceTarget::native_views_of_frame).
    pub fn announce(&self, frame: NativeViewsOfFrame<'_>) {
        self.state.lock().announced = Some(FramePlaces {
            placed: frame.placed.to_vec(),
            is_opaque: !frame.surface_shows_them,
        });
    }

    /// Where the announced frame shows the views; `None` once it settled. For a host that puts a
    /// surface on the screen for the first time together with the views of its frame.
    #[must_use]
    pub fn announced(&self) -> Option<FramePlaces> {
        self.state.lock().announced.clone()
    }

    /// Whether the announced frame shows the views elsewhere than the one on the screen: for a
    /// host that presents such a frame in one step with the move.
    #[must_use]
    pub fn is_moving(&self) -> bool {
        let state = self.state.lock();
        (state.announced.as_ref()).is_some_and(|frame| *frame != state.seen)
    }

    /// Takes [`SurfaceTarget::native_views_settled`](crate::SurfaceTarget::native_views_settled):
    /// the places of the frame, where it is on the screen now and differs from the one before.
    #[must_use = "the host brings the views there"]
    pub fn settle(&self, presented: bool) -> Option<FramePlaces> {
        let mut state = self.state.lock();
        let frame = state.announced.take().filter(|_| presented)?;
        if state.seen == frame {
            return None;
        }
        state.seen = frame.clone();
        Some(frame)
    }

    /// The frame on the screen.
    #[must_use]
    pub fn seen(&self) -> FramePlaces {
        self.state.lock().seen.clone()
    }

    /// Whether the frame on the screen shows `view`, or the one being presented does. A frame that
    /// waits for the thread that presents is not known here.
    #[must_use]
    pub fn is_needed(&self, view: NativeViewId) -> bool {
        let state = self.state.lock();
        let shows = |frame: &FramePlaces| frame.of(view).is_some();
        shows(&state.seen) || state.announced.as_ref().is_some_and(shows)
    }
}
