//! [`HoldOrientation`]: the screen stays one way up while its child is shown.

use flui_foundation::CreationSite;
use flui_platform::{ScreenOrientation, SubmitError};
use flui_view::prelude::*;
use flui_view::{OrientationHold, WindowHandle};

use crate::interaction::hidden_scope::HiddenScope;

/// Holds the screen in one orientation while its child is shown: a film on its
/// side, a game that is steered by tilting the device.
///
/// It turns as the application's package says once no `HoldOrientation` is
/// shown: this one is unmounted, its `orientation` is `None`, or its page is
/// covered by another one or hidden. Of several shown at once the one that was
/// shown last decides, and changing what an older one asks for does not bring
/// it forward.
///
/// Desktops turn no screen, nor does a large display of Android or an iPad
/// (which from iPadOS 26 stays as it is for
/// [`Current`](ScreenOrientation::Current)); a browser does for a page that is
/// [`Fullscreen`](crate::Fullscreen). There it is its child and nothing else, so
/// a layout goes by the size it is given and never by what it asked for. An
/// application that is always upright says so in its `flui.toml`
/// (`[app] orientation`), which holds from its first picture on.
///
/// ```rust
/// # use flui_widgets::prelude::*;
/// use flui_widgets::ScreenOrientation;
///
/// let _ = HoldOrientation::new(ScreenOrientation::Landscape, Text::new("a film"));
/// ```
#[derive(Clone, Debug, StatefulView)]
pub struct HoldOrientation {
    orientation: Option<ScreenOrientation>,
    child: BoxedView,
    #[view(site)]
    site: CreationSite,
}

impl HoldOrientation {
    /// Hold the screen in `orientation` while `child` is shown; `None` holds
    /// nothing.
    #[must_use]
    #[track_caller]
    pub fn new(orientation: impl Into<Option<ScreenOrientation>>, child: impl IntoView) -> Self {
        Self {
            orientation: orientation.into(),
            child: child.into_view().boxed(),
            site: CreationSite::here(),
        }
    }
}

/// The window's orientation, held while the widget asks for one and is shown.
#[derive(Debug)]
pub struct HoldOrientationState {
    window: Option<WindowHandle>,
    orientation: Option<ScreenOrientation>,
    out_of_sight: bool,
    hold: Option<OrientationHold>,
}

impl HoldOrientationState {
    fn follow_sight(&mut self, ctx: &dyn LifecycleContext) {
        self.out_of_sight = HiddenScope::is_out_of_sight(ctx);
        self.follow();
    }

    fn follow(&mut self) {
        let Some((wanted, window)) = self.orientation.zip(self.window.as_ref()) else {
            self.hold = None;
            return;
        };
        let asked = match &self.hold {
            // Kept behind another page, it knows which way up its own one was.
            Some(hold) if self.out_of_sight => {
                hold.cover();
                hold.set(wanted)
            }
            Some(hold) => hold.set(wanted).and_then(|()| hold.uncover()),
            None if self.out_of_sight => Ok(()),
            None => window
                .hold_orientation(wanted)
                .map(|hold| self.hold = Some(hold)),
        };
        match asked {
            Ok(()) => {}
            // Nothing is held rather than what it asked for before.
            Err(error) => {
                self.hold = None;
                if error != SubmitError::Closed {
                    tracing::debug!(%error, "the screen is held in no orientation");
                }
            }
        }
    }
}

impl StatefulView for HoldOrientation {
    type State = HoldOrientationState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        HoldOrientationState {
            window: ctx.window(),
            orientation: self.orientation,
            out_of_sight: false,
            hold: None,
        }
    }
}

impl ViewState<HoldOrientation> for HoldOrientationState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.follow_sight(ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.follow_sight(ctx);
    }

    fn did_update_view(&mut self, _old: &HoldOrientation, new: &HoldOrientation) {
        self.orientation = new.orientation;
        self.follow();
    }

    fn build(&self, view: &HoldOrientation, _ctx: &dyn BuildContext) -> impl IntoView {
        view.child.clone()
    }
}
