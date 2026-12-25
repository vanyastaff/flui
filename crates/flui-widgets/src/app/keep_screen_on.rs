//! [`KeepScreenOn`]: the display stays lit while its child is shown.

use flui_foundation::CreationSite;
use flui_platform::SubmitError;
use flui_view::prelude::*;
use flui_view::{ScreenHold, WindowHandle};

use crate::interaction::hidden_scope::HiddenScope;

/// Keeps the display lit while its child is shown, though nobody touches the
/// machine: a video, a recipe, a route.
///
/// The screen turns off as the user set it once no `KeepScreenOn` of the window
/// is shown: this one is unmounted or not [`enabled`](Self::enabled), its page
/// is covered by another one or hidden (an [`Offstage`](crate::Offstage), the
/// tab of an [`IndexedStack`](crate::IndexedStack) that is not in front), or the
/// window itself is out of sight. Several of them never undo one another.
///
/// Where the platform keeps no screen on, it is its child and nothing else.
/// Code without a widget takes a hold with
/// [`WindowHandle::keep_screen_on`](flui_view::WindowHandle::keep_screen_on),
/// which says when the platform refuses.
///
/// ```rust
/// # use flui_widgets::prelude::*;
/// # let playing = true;
/// let _ = KeepScreenOn::new(Text::new("a film")).enabled(playing);
/// ```
#[derive(Clone, Debug, StatefulView)]
pub struct KeepScreenOn {
    enabled: bool,
    child: BoxedView,
    #[view(site)]
    site: CreationSite,
}

impl KeepScreenOn {
    /// Keep the screen on while `child` is shown.
    #[must_use]
    #[track_caller]
    pub fn new(child: impl IntoView) -> Self {
        Self {
            enabled: true,
            child: child.into_view().boxed(),
            site: CreationSite::here(),
        }
    }

    /// Whether the screen is kept on (default `true`): `false` while the film
    /// is paused.
    #[must_use]
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

/// The window's screen, held while the widget asks for it and is shown.
#[derive(Debug)]
pub struct KeepScreenOnState {
    window: Option<WindowHandle>,
    enabled: bool,
    out_of_sight: bool,
    hold: Option<ScreenHold>,
}

impl KeepScreenOnState {
    fn follow_sight(&mut self, ctx: &dyn LifecycleContext) {
        self.out_of_sight = HiddenScope::is_out_of_sight(ctx);
        self.follow();
    }

    fn follow(&mut self) {
        if !self.enabled || self.out_of_sight {
            self.hold = None;
        } else if self.hold.is_none()
            && let Some(window) = &self.window
        {
            match window.keep_screen_on() {
                Ok(hold) => self.hold = Some(hold),
                Err(SubmitError::Closed) => {}
                Err(error) => tracing::debug!(%error, "the screen is not kept on"),
            }
        }
    }
}

impl StatefulView for KeepScreenOn {
    type State = KeepScreenOnState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        KeepScreenOnState {
            window: ctx.window(),
            enabled: self.enabled,
            out_of_sight: false,
            hold: None,
        }
    }
}

impl ViewState<KeepScreenOn> for KeepScreenOnState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.follow_sight(ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.follow_sight(ctx);
    }

    fn did_update_view(&mut self, _old: &KeepScreenOn, new: &KeepScreenOn) {
        self.enabled = new.enabled;
        self.follow();
    }

    fn build(&self, view: &KeepScreenOn, _ctx: &dyn BuildContext) -> impl IntoView {
        view.child.clone()
    }
}
