//! The application's own links, opened from outside its windows.
//!
//! A service that shows something of the application's elsewhere (a
//! notification) names a link for each thing the user may press. Where the
//! system hands the press back to the process, the provider opens the link
//! through [`AppLinks`], and it takes the way of every link the system opens
//! the application with ([`OpenedItems`](crate::OpenedItems)); a press after the process
//! ended starts the application with the same link.

use std::collections::VecDeque;
use std::fmt;
use std::sync::Arc;

use flui_foundation::sync::CrossThreadMutex;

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

/// The application's own links as its run will say them, for a provider the
/// system calls before anything acquires it.
///
/// A plugin registers before the run starts, and Apple hands the press that
/// started the application to whoever listens as the launch ends: its listener
/// is made at the registration with this in hand. Callable from any thread.
#[derive(Clone, Default)]
pub struct RunAppLinks(Arc<CrossThreadMutex<Option<Result<AppLinks, UnsupportedReason>>>>);

impl RunAppLinks {
    /// The links, or why none reaches the application. Before the run says,
    /// the application declares none, or the links are those of a run that
    /// ended on this thread, which open nothing.
    ///
    /// # Errors
    ///
    /// Why no link of the application would reach it.
    pub fn get(&self) -> Result<AppLinks, UnsupportedReason> {
        let links = self.0.lock().clone();
        links.unwrap_or(Err(AppLinks::UNDECLARED))
    }

    /// Say `links` from now on.
    pub(super) fn route(&self, links: Result<AppLinks, UnsupportedReason>) {
        let before = self.0.lock().replace(links);
        // A route is the composition root's: dropped with the lock released.
        drop(before);
    }
}

impl fmt::Debug for RunAppLinks {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("RunAppLinks")
            .field(&self.get().is_ok())
            .finish()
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
    ///
    /// The scheme and the host of a link that does are left in lower case:
    /// they mean the same in any (RFC 3986, section 6.2.2.1), but Android
    /// finds no application for `Notes:` where the manifest says `notes`.
    #[must_use]
    pub fn admit(&self, link: &mut str) -> bool {
        let admits = self.0.admits(link);
        if admits {
            lower_scheme_and_host(link);
        }
        admits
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

fn lower_scheme_and_host(link: &mut str) {
    let Some(colon) = link.find(':') else {
        return;
    };
    let (scheme, rest) = link.split_at_mut(colon);
    scheme.make_ascii_lowercase();
    if rest.starts_with("://") {
        let end = rest[3..]
            .find(['/', '?', '#'])
            .map_or(rest.len(), |at| at + 3);
        let host = rest[..end].rfind('@').map_or(3, |at| at + 1);
        rest[host..end].make_ascii_lowercase();
    }
}

impl fmt::Debug for AppLinks {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AppLinks").finish_non_exhaustive()
    }
}
