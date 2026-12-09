//! Navigation addressed to a presentation from outside its widgets (ADR-0330 §5).

use std::cell::Cell;

use flui_foundation::PresentationId;
use flui_view::navigation::{
    NavigationIntent, NavigationRefused, OpenDeclarations, OpenUrlRefused, OpenedUrl,
};

use super::UiRuntime;

impl UiRuntime {
    /// Apply `intent` to presentation `presentation`'s URL owner, the
    /// outermost `Router` of its tree, as Flutter's Router applies the route
    /// information the platform reports. This is where a location a
    /// development tool asks for enters the tree, and where
    /// [`open_url`](Self::open_url) hands an admitted URL's path. The owner
    /// runs inside this UI runtime's owner scope, and its edit is built on
    /// the next frame.
    ///
    /// # Errors
    ///
    /// [`NavigationRefused::NoPresentation`] when this UI runtime hosts no
    /// such presentation; [`NavigationRefused::NoUrlOwner`] when its tree has
    /// no `Router`; and whatever the Router refuses with
    /// ([`NavigationRefused::NoMatch`] for a path none of its routes match,
    /// [`NavigationRefused::Busy`] in the middle of another edit or a build).
    /// A refused intent leaves the stack unchanged.
    pub fn navigate(
        &self,
        presentation: PresentationId,
        intent: NavigationIntent,
    ) -> Result<(), NavigationRefused> {
        let state = self
            .presentations
            .get(presentation)
            .ok_or(NavigationRefused::NoPresentation)?;
        let slot = state.url_owner.clone();
        // The edit's own hooks (`PopScope`, observers, `Route::dispose`) are user
        // code: the platform hears the stack the edit left even when one of them
        // panics, and that first panic resumes afterwards.
        let mut failure = flui_foundation::panic::FirstPanic::new();
        let result = failure.contain(|| self.enter(|_| slot.navigate(intent)));
        failure.contain(|| {
            if let Some(state) = self.presentations.get(presentation) {
                state.sync_system_navigation();
            }
        });
        failure.resume();
        result.expect("BUG: the navigation ran when no panic resumed")
    }

    /// Deliver a system Back action from the platform shell (Android's
    /// `OnBackInvokedCallback` or the browser's `popstate` listener) to
    /// `presentation` (ADR-0255, ADR-0330 §5).
    ///
    /// Dispatches a `NamedKey::GoBack` press and release through the
    /// presentation's focus tree so focused nested routes, modal dialogs and
    /// custom `BackIntent` actions run first, falling back to the presentation's
    /// active route stacks (`NavigationOp::Pop`) when keyboard focus sits above
    /// every route scope. The press is the one a pointer's back button makes
    /// (`FocusManager::dispatch_pointer_back`): it neither shows keyboard focus
    /// nor ends a held keyboard key. The window's
    /// [`PlatformSystemNavigation`](flui_platform::PlatformSystemNavigation)
    /// state is sent again before returning, even when it did not change, so a
    /// shell that popped its own entry (the browser's sentinel) re-arms it after
    /// a `PopScope` refused the pop.
    pub fn handle_system_back(&self, presentation: PresentationId) -> bool {
        use flui_platform::input::keyboard::{KeyPress, KeyState};

        let Some(state) = self.presentations.get(presentation) else {
            return false;
        };
        if state.closing_requested.get()
            || self.host_lifecycle.get()
                == super::HostLifecycle::Observed(flui_scheduler::AppLifecycleState::Detached)
        {
            return false;
        }
        self.enter(|_| {
            let clock = state.clock();
            let now = clock.now();
            clock.stamp_input_epoch(now);
            let time = self.event_time_at(now);
            let handled = Cell::new(false);
            let dispatch = Self::dispatch_after_pending_motion(state, || {
                // Each step is user code; a panic in one still lets the next run.
                let mut steps = flui_foundation::panic::FirstPanic::new();
                steps.contain(|| {
                    handled.set(
                        state
                            .focus_manager()
                            .dispatch_pointer_back(KeyState::Down(KeyPress::First), time)
                            .is_handled(),
                    );
                });
                steps.contain(|| {
                    let _ = state
                        .focus_manager()
                        .dispatch_pointer_back(KeyState::Up, time);
                });
                if !handled.get() {
                    steps.contain(|| handled.set(state.url_owner.pop_back()));
                }
                steps.resume();
            });
            // Sent again whatever it was: the shell popped its own entry.
            state.system_navigation.forget_delivery();
            self.finish_addressed_input_dispatch(state, dispatch);
            handled.get()
        })
    }

    /// Open `url`, a URL the platform opened for presentation
    /// `presentation`, as Flutter's engine hands a deep link to its Router:
    /// the URL is split ([`OpenedUrl::parse`]), admitted by the application's
    /// [`OpenDeclarations`], and its path is applied as a
    /// [`NavigationOp::Go`](flui_view::navigation::NavigationOp::Go), so the
    /// pages it shares with the current stack stay. A URL that arrives before
    /// the presentation's first frame, when no `Router` has mounted yet,
    /// becomes the location the first Router
    /// opens on (a cold start). Every host and the headless one open URLs
    /// through here, so the length bound, the declaration check and the cold
    /// start hold on every platform.
    ///
    /// # Errors
    ///
    /// The [`OpenUrlRefused`] of a URL that is too long, malformed or not
    /// declared, and [`OpenUrlRefused::Navigation`] with what
    /// [`navigate`](Self::navigate) refuses (`NoUrlOwner` only after the
    /// first frame). A refused URL leaves the stack unchanged.
    pub fn open_url(&self, presentation: PresentationId, url: &str) -> Result<(), OpenUrlRefused> {
        let url = OpenedUrl::parse(url)?;
        self.open_declarations
            .get()
            .admit(&url, self.page_origin.borrow().as_ref())?;
        let slot = self
            .presentations
            .get(presentation)
            .map(|state| state.url_owner.clone())
            .ok_or(NavigationRefused::NoPresentation)?;
        let path = url.path().clone();
        let mut failure = flui_foundation::panic::FirstPanic::new();
        let opened = failure.contain(|| self.enter(|_| slot.open_at(path)));
        failure.contain(|| {
            if let Some(state) = self.presentations.get(presentation) {
                state.sync_system_navigation();
            }
        });
        failure.resume();
        opened.expect("BUG: the open ran when no panic resumed")?;
        Ok(())
    }

    /// Set the URLs the application declares it opens, which
    /// [`open_url`](Self::open_url) admits from then on. The runner sets
    /// them from the application's `[package.metadata.flui.declares]`
    /// before the platform delivers the first URL.
    pub fn set_open_declarations(&self, declarations: OpenDeclarations) {
        self.open_declarations.set(declarations);
    }

    /// Admit, from then on, the URLs of `origin`, the page the application
    /// runs in on the web (`location.origin`: scheme, host and port), beside
    /// the declarations: a web application's own address opens it without
    /// naming its domain among the associated ones. Only that origin is
    /// admitted, compared whole ([`OpenedUrl::same_origin`]): another
    /// scheme, port or subdomain is still admitted by the declarations
    /// alone. The runner sets it from the web platform before the platform
    /// delivers the page's address.
    ///
    /// # Errors
    ///
    /// What [`OpenedUrl::parse`] refuses `origin` with; nothing is admitted
    /// then.
    pub fn set_page_origin(&self, origin: &str) -> Result<(), OpenUrlRefused> {
        let origin = OpenedUrl::parse(origin)?;
        if origin.host().is_none() {
            return Err(OpenUrlRefused::UndeclaredDomain { host: None });
        }
        *self.page_origin.borrow_mut() = Some(origin);
        Ok(())
    }
}
