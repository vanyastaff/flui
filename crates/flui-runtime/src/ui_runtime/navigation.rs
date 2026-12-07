//! Navigation addressed to a presentation from outside its widgets (ADR-0330 §5).

use flui_foundation::PresentationId;
use flui_view::navigation::{
    NavigationError, NavigationIntent, OpenDeclarations, OpenUrlError, OpenedUrl,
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
    /// [`NavigationError::NoPresentation`] when this UI runtime hosts no
    /// such presentation; [`NavigationError::NoUrlOwner`] when its tree has
    /// no `Router`; and whatever the Router refuses with
    /// ([`NavigationError::NoMatch`] for a path none of its routes match,
    /// [`NavigationError::Busy`] in the middle of another edit or a build).
    /// A refused intent leaves the stack unchanged.
    pub fn navigate(
        &self,
        presentation: PresentationId,
        intent: NavigationIntent,
    ) -> Result<(), NavigationError> {
        let slot = self
            .presentations
            .get(presentation)
            .map(|state| state.url_owner.clone())
            .ok_or(NavigationError::NoPresentation)?;
        self.enter(|_| slot.navigate(intent))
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
    /// The [`OpenUrlError`] of a URL that is too long, malformed or not
    /// declared, and [`OpenUrlError::Navigation`] with what
    /// [`navigate`](Self::navigate) refuses (`NoUrlOwner` only after the
    /// first frame). A refused URL leaves the stack unchanged.
    pub fn open_url(&self, presentation: PresentationId, url: &str) -> Result<(), OpenUrlError> {
        let url = OpenedUrl::parse(url)?;
        self.open_declarations
            .get()
            .admit(&url, self.page_origin.borrow().as_ref())?;
        let slot = self
            .presentations
            .get(presentation)
            .map(|state| state.url_owner.clone())
            .ok_or(NavigationError::NoPresentation)?;
        let path = url.path().clone();
        Ok(self.enter(|_| slot.open_at(path))?)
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
    pub fn set_page_origin(&self, origin: &str) -> Result<(), OpenUrlError> {
        let origin = OpenedUrl::parse(origin)?;
        if origin.host().is_none() {
            return Err(OpenUrlError::UndeclaredDomain { host: None });
        }
        *self.page_origin.borrow_mut() = Some(origin);
        Ok(())
    }
}
