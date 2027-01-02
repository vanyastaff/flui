//! [`Fullscreen`]: the window is fullscreen while its child is shown.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;

use flui_foundation::CreationSite;
use flui_platform::SubmitError;
use flui_view::handler::{EventCallback, event_callback};
use flui_view::prelude::*;
use flui_view::{EventOutcome, FullscreenHold, WindowHandle, WindowSubscription, WriterSource};

use crate::interaction::hidden_scope::HiddenScope;

/// Has the window fullscreen while its child is shown: a film, a presentation, a
/// game. On a phone the system bars are hidden, and a swipe from the edge shows
/// them for a moment; on a desktop the window fills its display.
///
/// The window has the mode it had before once no `Fullscreen` is shown: this one
/// is unmounted or not [`enabled`](Self::enabled), or its page is covered by
/// another one or hidden. Where the user leaves fullscreen, by Escape or by the
/// window's own button, [`on_leave`](Self::on_leave) hears it, and the window
/// stays as the user left it until this widget is enabled anew.
///
/// The camera's cutout stays in the [`SafeArea`](crate::SafeArea). A browser
/// enters only as an answer to a press, so a page is shown enabled by the
/// button that opened it.
///
/// ```rust
/// # use flui_widgets::prelude::*;
/// # let (large, shrink) = (true, |_: &mut EventContext<'_>| {});
/// let _ = Fullscreen::new(Text::new("a film"))
///     .enabled(large)
///     .on_leave(shrink);
/// ```
#[derive(Clone, StatefulView)]
pub struct Fullscreen {
    enabled: bool,
    on_leave: Option<EventCallback>,
    child: BoxedView,
    #[view(site)]
    site: CreationSite,
}

impl fmt::Debug for Fullscreen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Fullscreen")
            .field("enabled", &self.enabled)
            .field("on_leave", &self.on_leave.is_some())
            .finish_non_exhaustive()
    }
}

impl Fullscreen {
    /// Have the window fullscreen while `child` is shown.
    #[must_use]
    #[track_caller]
    pub fn new(child: impl IntoView) -> Self {
        Self {
            enabled: true,
            on_leave: None,
            child: child.into_view().boxed(),
            site: CreationSite::here(),
        }
    }

    /// Whether the window is fullscreen (default `true`): `false` shows the same
    /// child in the window as it is.
    #[must_use]
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Hears that the window left fullscreen while this widget asked for it.
    #[must_use]
    #[track_caller]
    pub fn on_leave<R: EventOutcome>(
        mut self,
        callback: impl Fn(&mut EventContext<'_>) -> R + 'static,
    ) -> Self {
        self.on_leave = Some(event_callback(callback));
        self
    }
}

/// What the window's states are read against.
struct WatchedStates {
    writer: WriterSource,
    hold: RefCell<Option<FullscreenHold>>,
    /// The leaving was told, or the hold has not left.
    told: Cell<bool>,
    on_leave: RefCell<Option<EventCallback>>,
}

impl WatchedStates {
    fn state_came(&self) {
        let has_left = self
            .hold
            .borrow()
            .as_ref()
            .is_some_and(FullscreenHold::has_left);
        if self.told.replace(has_left) || !has_left {
            return;
        }
        let on_leave = self.on_leave.borrow().clone();
        if let Some(on_leave) = on_leave {
            self.writer.write(|ctx| on_leave(ctx));
        }
    }
}

/// The window's mode, held while the widget asks for it and is shown.
pub struct FullscreenState {
    window: Option<WindowHandle>,
    enabled: bool,
    out_of_sight: bool,
    /// The user had left fullscreen as the page was covered: uncovered, it does
    /// not enter again.
    was_left: Cell<bool>,
    watched_states: Rc<WatchedStates>,
    _states: Option<WindowSubscription>,
}

impl fmt::Debug for FullscreenState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FullscreenState")
            .field("enabled", &self.enabled)
            .field("out_of_sight", &self.out_of_sight)
            .finish_non_exhaustive()
    }
}

impl FullscreenState {
    fn follow_sight(&mut self, ctx: &dyn LifecycleContext) {
        self.out_of_sight = HiddenScope::is_out_of_sight(ctx);
        self.follow();
    }

    fn follow(&self) {
        if !self.enabled {
            self.was_left.set(false);
        }
        let wanted = self.enabled && !self.out_of_sight && !self.was_left.get();
        let held = self.watched_states.hold.borrow().is_some();
        if wanted == held {
            return;
        }
        let hold = self.window.as_ref().filter(|_| wanted).and_then(|window| {
            match window.enter_fullscreen() {
                Ok(hold) => Some(hold),
                Err(SubmitError::Closed) => None,
                Err(error) => {
                    tracing::debug!(%error, "the window does not enter fullscreen");
                    None
                }
            }
        });
        self.watched_states.told.set(false);
        // Let go with no borrow held: the drop asks the window.
        let before = self.watched_states.hold.replace(hold);
        if self.enabled && before.as_ref().is_some_and(FullscreenHold::has_left) {
            self.was_left.set(true);
        }
        drop(before);
    }
}

impl StatefulView for Fullscreen {
    type State = FullscreenState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let window = ctx.window();
        let watched_states = Rc::new(WatchedStates {
            writer: ctx.writer_source(),
            hold: RefCell::new(None),
            told: Cell::new(false),
            on_leave: RefCell::new(self.on_leave.clone()),
        });
        let states = window.as_ref().and_then(|window| {
            let watched_states = Rc::downgrade(&watched_states);
            let states = window.subscribe(move |_| {
                if let Some(watched_states) = watched_states.upgrade() {
                    watched_states.state_came();
                }
            });
            Some(states.ok()?.1)
        });
        FullscreenState {
            window,
            enabled: self.enabled,
            out_of_sight: false,
            was_left: Cell::new(false),
            watched_states,
            _states: states,
        }
    }
}

impl ViewState<Fullscreen> for FullscreenState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.follow_sight(ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.follow_sight(ctx);
    }

    fn did_update_view(&mut self, _old: &Fullscreen, new: &Fullscreen) {
        self.enabled = new.enabled;
        drop(self.watched_states.on_leave.replace(new.on_leave.clone()));
        self.follow();
    }

    fn build(&self, view: &Fullscreen, _ctx: &dyn BuildContext) -> impl IntoView {
        view.child.clone()
    }
}
