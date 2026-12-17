//! A theme's background as the colour its window clears to (ADR-0469 §1).

use flui_painting::styling::OpaqueColor;
use flui_view::WindowHandle;
use flui_view::prelude::*;

/// Sets the colour the window this view is presented in clears to under its
/// content, while it is mounted and whenever the colour it is given changes:
/// how an application shell (`MaterialApp`, `CupertinoApp`) hands its
/// theme's background to the window. `None` leaves the window's colour as it
/// is, as does a presentation without a window.
///
/// Workspace plumbing (`__private`): an application sets the colour with
/// `AppConfig::background` or `WindowHandle::set_background`.
#[derive(Clone, Debug, StatefulView)]
pub struct WindowBackground {
    color: Option<OpaqueColor>,
    child: BoxedView,
}

impl WindowBackground {
    /// Hand `color` to the window `child` is presented in.
    #[must_use]
    pub fn new(color: Option<OpaqueColor>, child: impl IntoView) -> Self {
        Self {
            color,
            child: child.into_view().boxed(),
        }
    }
}

/// The window the view is presented in, acquired when the state is created,
/// and the colour the view was first given.
#[derive(Debug)]
pub struct WindowBackgroundState {
    window: Option<WindowHandle>,
    first: Option<OpaqueColor>,
}

impl WindowBackgroundState {
    fn apply(&self, color: Option<OpaqueColor>) {
        if let (Some(window), Some(color)) = (&self.window, color) {
            // A window that closed draws no more frames.
            let _ = window.set_background(color);
        }
    }
}

impl StatefulView for WindowBackground {
    type State = WindowBackgroundState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        WindowBackgroundState {
            window: ctx.window(),
            first: self.color,
        }
    }
}

impl ViewState<WindowBackground> for WindowBackgroundState {
    fn init_state(&mut self, _ctx: &dyn LifecycleContext) {
        self.apply(self.first);
    }

    fn did_update_view(&mut self, old: &WindowBackground, new: &WindowBackground) {
        if old.color != new.color {
            self.apply(new.color);
        }
    }

    fn build(&self, view: &WindowBackground, _ctx: &dyn BuildContext) -> impl IntoView {
        view.child.clone()
    }
}
