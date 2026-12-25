//! The application's own links, opened from outside its windows.
//!
//! A service that shows something of the application's elsewhere (a
//! notification) names a link for each thing the user may press. Where the
//! system hands the press back to the process, the provider opens the link
//! through [`AppLinks`], and it takes the way of every link the system opens
//! the application with ([`Opened`](crate::Opened)); a press after the process
//! ended starts the application with the same link.

use std::collections::VecDeque;
use std::fmt;
use std::sync::Arc;

use crate::UnsupportedReason;

/// What the running application does with its own links: the composition
/// root's side of [`AppLinks`].
///
/// Callable from any thread, since the system answers a provider on one of its
/// own.
pub trait AppLinkRoute: Send + Sync + 'static {
    /// Whether `link` reaches the application whoever opens it, the system
    /// included.
    fn admits(&self, link: &str) -> bool;

    /// Open `link` at a coming owner turn, as one the system opened the
    /// running application with.
    ///
    /// # Errors
    ///
    /// Why it is not opened; the link is dropped.
    fn open(&self, link: String) -> Result<(), AppLinkRefused>;
}

/// Why a link of the application was not opened in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum AppLinkRefused {
    /// The application is ending.
    #[error("the application is ending")]
    Ending,
    /// As many links wait for the application as it keeps.
    #[error("too many links wait for the application")]
    Full,
}

/// The links that wait for the owner's turn: what every [`AppLinkRoute`]
/// keeps, so that a test's host refuses what a runner's does.
#[derive(Debug)]
pub struct WaitingLinks(Option<VecDeque<String>>);

impl WaitingLinks {
    /// The most links that wait. Each is a press of the user's, so more is a
    /// loop.
    pub const MAX: usize = 16;

    /// No link waits.
    #[must_use]
    pub const fn new() -> Self {
        Self(Some(VecDeque::new()))
    }

    /// Let `link` wait.
    ///
    /// # Errors
    ///
    /// [`Full`](AppLinkRefused::Full) past [`MAX`](Self::MAX), and
    /// [`Ending`](AppLinkRefused::Ending) after [`end`](Self::end).
    pub fn push(&mut self, link: String) -> Result<(), AppLinkRefused> {
        let waiting = self.0.as_mut().ok_or(AppLinkRefused::Ending)?;
        if waiting.len() >= Self::MAX {
            return Err(AppLinkRefused::Full);
        }
        waiting.push_back(link);
        Ok(())
    }

    /// The links that wait, in the order they came; none waits any more.
    pub fn take(&mut self) -> impl IntoIterator<Item = String> + use<> {
        self.0.as_mut().map_or_else(VecDeque::new, std::mem::take)
    }

    /// Refuse every link from now on; how many waited.
    pub fn end(&mut self) -> usize {
        self.0.take().map_or(0, |links| links.len())
    }
}

impl Default for WaitingLinks {
    fn default() -> Self {
        Self::new()
    }
}

/// Opens links the application declares in the running application.
///
/// The application's, not a UI runtime's: it still opens a link after the
/// runtime of the widget that acquired it retired. Cheap to clone; callable
/// from any thread.
#[derive(Clone)]
pub struct AppLinks(Arc<dyn AppLinkRoute>);

impl AppLinks {
    /// The refusal of an application that declares no link of its own.
    pub const UNDECLARED: UnsupportedReason = UnsupportedReason::NotDeclared {
        what: "a URL scheme ([package.metadata.flui.declares] url-schemes)",
    };

    /// Links that take `route`.
    #[must_use]
    pub fn new(route: impl AppLinkRoute) -> Self {
        Self(Arc::new(route))
    }

    /// Whether `link` reaches the application whoever opens it: of a scheme it
    /// declares or, on the Web, of its page's origin. A link of a web domain it
    /// declares does not, since a desktop opens that in the browser.
    #[must_use]
    pub fn admits(&self, link: &str) -> bool {
        self.0.admits(link)
    }

    /// Open `link` at a coming owner turn, in the window of the application a
    /// link the system opens would reach.
    ///
    /// # Errors
    ///
    /// Why it is not opened; the link is dropped.
    pub fn open(&self, link: impl Into<String>) -> Result<(), AppLinkRefused> {
        self.0.open(link.into())
    }
}

impl fmt::Debug for AppLinks {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AppLinks").finish_non_exhaustive()
    }
}
