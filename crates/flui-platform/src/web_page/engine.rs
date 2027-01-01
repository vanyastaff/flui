//! What an engine implements, and the end of a page it reports to.

use std::rc::{Rc, Weak};

use flui_foundation::geometry::{Point, Size};

use super::held::Core;
use super::rules::{GoingBy, GoingTo, NavigationDecision, NavigationId, PageTarget, WebPageRules};
use super::state::{PageFacts, PageMessage};
use crate::Unsupported;
use crate::native_view::{FocusSide, NativeViewMessage, NativeViewMounting};

/// The system's engine of web pages, which a capability crate implements (ADR-0597 §4).
///
/// It is called on the owner thread, as the pages it opens are.
pub trait WebPageEngine: 'static {
    /// Whether it asks [`EngineEnd::may_go`] before the main frame goes anywhere. A page is shown
    /// by one that does not under [`WebPageRules::anywhere`] alone.
    fn asks_where_a_page_goes(&self) -> bool;

    /// Makes a page that shows nothing. It says to `end` when it is there
    /// ([`EngineEnd::made`]) or that it will not be ([`EngineEnd::refused`]), in this call or
    /// later.
    ///
    /// The page has windows, downloads, printing, files dropped on it, the browser's keys,
    /// permissions and developer tools off, and answers a script's dialogs as if the user
    /// dismissed them. A file the user picks for a field of it is the user's to give.
    fn open(&self, end: EngineEnd) -> Box<dyn EnginePage>;
}

/// A page an engine made. Dropping it ends the page.
///
/// The methods take `&self`: an engine may run a loop of the system's inside
/// [`message`](Self::message), and the application calls [`go`](Self::go) from it.
pub trait EnginePage: 'static {
    /// Shows `to`. Called after [`EngineEnd::made`] alone.
    fn go(&self, to: &PageTarget);

    /// Takes a step of the page's own. Called after [`EngineEnd::made`] alone.
    fn step(&self, step: PageStep);

    /// Goes to a container, from the one it is in if it is in one, and says to its
    /// [`events`](NativeViewMounting::events) that it is ready as soon as it has something to
    /// show, which may be at once. With `None` it rests: hidden, muted and, where the engine can,
    /// suspended. It may come before [`EngineEnd::made`].
    fn place(&self, at: Option<NativeViewMounting>);

    /// What assistive technology is to call the page from now on; nothing for an empty label, as
    /// before the first call. An engine whose pages tell their own titles there needs none.
    fn labelled(&self, _label: &str) {}

    /// [`MountedNativeView::resized`](crate::native_view::MountedNativeView::resized) of its
    /// container.
    fn resized(&self, _size: Size<f64>, _scale: f64) {}

    /// [`MountedNativeView::moved`](crate::native_view::MountedNativeView::moved) of its container.
    fn moved(&self, _origin: Point<f64>) {}

    /// [`MountedNativeView::focus`](crate::native_view::MountedNativeView::focus) of its container.
    fn focus(&self, _from: FocusSide) {}

    /// [`MountedNativeView::unfocus`](crate::native_view::MountedNativeView::unfocus) of its
    /// container.
    fn unfocus(&self) {}

    /// [`MountedNativeView::message`](crate::native_view::MountedNativeView::message) of its
    /// container.
    fn message(&self, _message: &NativeViewMessage) -> Option<isize> {
        None
    }
}

/// A step of a page's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "an engine that leaves one out does not compile"
)]
pub enum PageStep {
    /// To the page before this one in its history.
    Back,
    /// To the page after this one in its history.
    Forward,
    /// The same page anew. It may be a text the page went back to, which stays as it is: an engine
    /// that asks about such a reload is told so.
    Reload,
    /// What is on its way is given up.
    Stop,
}

/// The end of a page that its engine holds: the questions it asks and what it reports.
///
/// Owner-thread, cheap to clone. A question is answered in place, by the rules of the page and
/// with no code of the application. What is reported reaches the application at a turn of the
/// owner, never inside the engine's call. One whose page is gone, or has another engine by now,
/// answers [`NavigationDecision::Stay`] and hears nothing.
#[derive(Clone, Debug)]
pub struct EngineEnd {
    core: Weak<Core>,
    /// Which engine of the page it is.
    serial: u64,
}

impl EngineEnd {
    pub(super) fn new(core: &Rc<Core>, serial: u64) -> Self {
        Self {
            core: Rc::downgrade(core),
            serial,
        }
    }

    fn with<R>(&self, call: impl FnOnce(&Rc<Core>, u64) -> R) -> Option<R> {
        self.core.upgrade().map(|core| call(&core, self.serial))
    }

    /// The rules of the page; `None` once it is gone.
    #[must_use]
    pub fn rules(&self) -> Option<Rc<WebPageRules>> {
        self.with(|core, _| core.rules())
    }

    /// The engine's page is there, and is told where to go.
    pub fn made(&self) {
        self.with(Core::made);
    }

    /// The engine makes no page here.
    pub fn refused(&self, why: Unsupported) {
        self.with(|core, serial| core.refused(serial, why));
    }

    /// The engine's page went by itself: its process ended, or was never there for a reason of
    /// this moment.
    pub fn lost(&self, why: &str) {
        self.with(|core, serial| core.lost(serial, why));
    }

    /// Whether the main frame may go somewhere, also where a window of its own was asked for. It is
    /// asked before a byte is loaded, by an engine that knows by then what it asks: another one
    /// stops what may not go as soon as it does. What goes on inside a document asks nothing.
    #[must_use]
    pub fn may_go(&self, to: GoingTo<'_>, by: GoingBy) -> NavigationDecision {
        (self.with(|core, serial| core.may_go(serial, to, by))).unwrap_or(NavigationDecision::Stay)
    }

    /// The engine began on a navigation.
    pub fn began(&self, navigation: NavigationId) {
        self.with(|core, serial| core.began(serial, navigation));
    }

    /// The document of a navigation took the place of the one before.
    pub fn committed(&self, navigation: NavigationId) {
        self.with(|core, serial| core.committed(serial, navigation));
    }

    /// How a navigation ended.
    pub fn ended(&self, navigation: NavigationId, end: NavigationEnd<'_>) {
        self.with(|core, serial| core.ended(serial, navigation, end));
    }

    /// What the page is now, whole.
    pub fn facts(&self, facts: PageFacts) {
        self.with(|core, serial| core.facts(serial, facts));
    }

    /// The main frame said `text`; what any other frame says is not reported. `origin` is the
    /// engine's own word for who speaks, an address of it or the origin alone.
    pub fn heard(&self, origin: &str, text: &str) {
        self.with(|core, serial| {
            core.heard(serial, origin, |origin| PageMessage::new(origin, text));
        });
    }
}

/// How a navigation ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "an engine writes it, for one report"
)]
pub enum NavigationEnd<'a> {
    /// All of it is there.
    Finished,
    /// It did not come, in the engine's own words.
    Failed(&'a str),
    /// It was given up: stopped, or it turned out to be no page.
    GivenUp,
}
