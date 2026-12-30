//! What an application reads of a page.

use std::collections::VecDeque;
use std::rc::Rc;

use crate::Unsupported;
use crate::http::HttpUrl;

/// A fact the engine tells of a page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a fact is told, will be, or never is"
)]
pub enum Told<T> {
    /// Not yet.
    #[default]
    NotYet,
    /// This engine never tells it, as a browser of a page of another origin.
    Never,
    /// It is this.
    Is(T),
}

impl<T> Told<T> {
    /// The fact, if it was told.
    pub fn ok(self) -> Option<T> {
        match self {
            Self::Is(fact) => Some(fact),
            Self::NotYet | Self::Never => None,
        }
    }

    /// The fact by reference.
    pub const fn as_ref(&self) -> Told<&T> {
        match self {
            Self::NotYet => Told::NotYet,
            Self::Never => Told::Never,
            Self::Is(fact) => Told::Is(fact),
        }
    }
}

/// What a page shows.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Shown {
    /// The page at this address, which has no fragment.
    Address(HttpUrl),
    /// The text the application gave.
    Text,
}

/// What an engine tells of a page, whole each time.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PageFacts {
    /// What it shows, not what was asked for.
    pub shown: Told<Shown>,
    /// Its title. At most [`MAX_TITLE_LEN`](Self::MAX_TITLE_LEN) bytes of it are kept.
    pub title: Told<Rc<str>>,
    /// Whether there is a page before it.
    pub can_go_back: Told<bool>,
    /// Whether there is a page after it.
    pub can_go_forward: Told<bool>,
}

impl PageFacts {
    /// The longest title that is kept, in bytes.
    pub const MAX_TITLE_LEN: usize = 1024;

    /// Nothing told yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Nothing that ever will be.
    #[must_use]
    pub fn never() -> Self {
        Self {
            shown: Told::Never,
            title: Told::Never,
            can_go_back: Told::Never,
            can_go_forward: Told::Never,
        }
    }

    pub(super) fn bounded(mut self) -> Self {
        if let Told::Is(title) = &self.title
            && title.len() > Self::MAX_TITLE_LEN
        {
            let kept = title.floor_char_boundary(Self::MAX_TITLE_LEN);
            self.title = Told::Is(title[..kept].into());
        }
        self
    }
}

/// What becomes of the navigation that began last.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Loading {
    /// Nothing is on its way.
    #[default]
    Idle,
    /// It is on its way.
    Started,
    /// All of it is there.
    Finished,
    /// It did not come, in the engine's own words.
    Failed(Rc<str>),
    /// What the application asked for leads to this address, which is no web page's.
    Refused(Rc<str>),
}

/// Whether an engine has the page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum PageEngine {
    /// The page was not shown yet.
    #[default]
    None,
    /// The engine makes it.
    Making,
    /// The engine has it.
    Live,
    /// The engine's page went by itself, in its own words. One lost while it was not shown is made
    /// anew as it is shown; one lost while it was, as the application asks it for something.
    Lost(Rc<str>),
    /// There is no page here: no engine makes one, or none of the windows that are to show it has
    /// native views. The second is over as another window shows the page.
    Refused(Unsupported),
    /// The engine asks nobody where a page goes, and the page is to be guarded: only
    /// [`WebPageRules::anywhere`](super::WebPageRules::anywhere) lets it be shown. So is every page
    /// in a browser.
    Unguarded,
}

/// The navigations of a page's own that went nowhere.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Refusals {
    /// How many there were.
    pub count: u64,
    /// Where the last one led, its first 2 KiB.
    pub last: Option<Rc<str>>,
}

/// What an application reads of a page, at one moment.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PageState {
    /// What the engine tells of it.
    pub facts: PageFacts,
    /// What becomes of what is on its way.
    pub loading: Loading,
    /// Whether an engine has it.
    pub engine: PageEngine,
    /// Where it tried to go and did not.
    pub refusals: Refusals,
    /// How many messages wait for the application.
    pub waiting: usize,
    /// How many were dropped: longer than [`PageMessage::MAX_LEN`], or past
    /// [`PageMessage::MAX_WAITING`].
    pub dropped: u64,
    /// Grows as what [`PageShowing::view`](super::PageShowing::view) answers may be another.
    pub places: u64,
}

/// What a page said to the application.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PageMessage {
    /// Who spoke: an origin that [`WebPageRules::hears`](super::WebPageRules::hears) names, as
    /// [`HttpUrl::origin`] writes it on every system.
    pub origin: Box<str>,
    /// What it said.
    pub text: Box<str>,
}

impl PageMessage {
    /// The longest message that is heard, in bytes.
    pub const MAX_LEN: usize = 64 * 1024;
    /// The most messages that wait for the application.
    pub const MAX_WAITING: usize = 64;

    pub(super) fn new(origin: Box<str>, text: &str) -> Option<Self> {
        (text.len() <= Self::MAX_LEN).then(|| Self {
            origin,
            text: text.into(),
        })
    }
}

/// The messages the application did not take yet.
#[derive(Debug, Default)]
pub(super) struct Inbox {
    waiting: VecDeque<PageMessage>,
    dropped: u64,
}

impl Inbox {
    /// Keeps `message`, which is `None` for one too long, if there is room for it.
    pub(super) fn put(&mut self, message: impl FnOnce() -> Option<PageMessage>) {
        let kept = (self.waiting.len() < PageMessage::MAX_WAITING)
            .then(message)
            .flatten();
        match kept {
            Some(message) => self.waiting.push_back(message),
            None => self.dropped += 1,
        }
    }

    pub(super) fn take(&mut self) -> Option<PageMessage> {
        self.waiting.pop_front()
    }

    pub(super) fn waiting(&self) -> usize {
        self.waiting.len()
    }

    pub(super) fn dropped(&self) -> u64 {
        self.dropped
    }
}
