//! Where a page may go and what it may say: plain data, and the one decision made by it.

use std::collections::{BTreeSet, VecDeque};
use std::rc::Rc;
use std::time::Duration;

use web_time::Instant;

use crate::http::HttpUrl;

/// What a page is allowed (ADR-0597 §3): nothing beyond the origins the application asks for,
/// until it is named here.
///
/// An origin is the scheme, the host and the port of an address, compared as [`HttpUrl`] writes
/// them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WebPageRules {
    allows: BTreeSet<Box<str>>,
    anywhere: bool,
    hears: BTreeSet<Box<str>>,
}

impl WebPageRules {
    /// The page stays in the origins the application asks for, and is not heard.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The page may go to the origin of `address` too.
    #[must_use]
    pub fn allows(mut self, address: &HttpUrl) -> Self {
        self.allows.insert(address.origin().into());
        self
    }

    /// The page may go to any web address. In a browser a page is shown under this alone, as
    /// nobody asks FLUI there where a page goes.
    #[must_use]
    pub fn anywhere(mut self) -> Self {
        self.anywhere = true;
        self
    }

    /// The application hears a page of the origin of `address`. It does not let the page go there.
    ///
    /// A page speaks to its application as each system has it, a text at a time:
    ///
    /// ```js
    /// const app = window.chrome?.webview ?? window.webkit?.messageHandlers?.flui;
    /// if (app) app.postMessage(text);  // Windows, macOS and iOS
    /// else parent.postMessage(text, "*");  // the Web
    /// ```
    #[must_use]
    pub fn hears(mut self, address: &HttpUrl) -> Self {
        self.hears.insert(address.origin().into());
        self
    }

    /// Whether the page may go to any web address.
    #[must_use]
    pub fn goes_anywhere(&self) -> bool {
        self.anywhere
    }

    /// Whether some origin is heard. Where none is, an engine opens the page no way to speak.
    #[must_use]
    pub fn hears_some(&self) -> bool {
        !self.hears.is_empty()
    }

    /// The origin an engine names, by an address or by the origin alone, if it is heard.
    fn hears_origin(&self, named: &str) -> Option<Box<str>> {
        let address = HttpUrl::try_new(named).ok()?;
        self.hears.get(address.origin()).cloned()
    }
}

/// What the application asked a page to show.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PageTarget {
    /// What is at an address.
    Address(HttpUrl),
    /// A text of HTML, which has an origin of nobody's.
    Text(Rc<str>),
}

/// One navigation of a page's main frame. A later one is greater.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NavigationId(u64);

/// Where an engine asks whether the main frame may go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "an engine writes it, for one question"
)]
pub enum GoingTo<'a> {
    /// To this address, as the engine writes it.
    Address(&'a str),
    /// To the text it was handed.
    Text,
}

/// What began a navigation, as far as the engine can prove.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "an engine writes it, for one question"
)]
pub enum GoingBy {
    /// A link, which the user `pressed` or a script did.
    Link {
        /// The user pressed it.
        pressed: bool,
    },
    /// A form sent off.
    Form,
    /// The server's answer to this navigation.
    Redirect(NavigationId),
    /// Back or forward.
    History,
    /// A reload.
    Reload,
    /// A script, or what the engine cannot tell. The application's own calls too: the page knows
    /// them by their address.
    Other,
}

/// What an engine does with a navigation it asked about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(clippy::exhaustive_enums, reason = "an engine matches it whole")]
pub enum NavigationDecision {
    /// It goes on, and is this one in every report.
    Go(NavigationId, PageChannel),
    /// It goes nowhere.
    Stay,
}

/// The way of a document to speak to the application.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(clippy::exhaustive_enums, reason = "an engine matches it whole")]
pub enum PageChannel {
    /// The origin is heard.
    Open,
    /// It is not. An engine that can closes the channel for the document.
    Closed,
}

/// The least time between two pages opened in the user's browser.
const BETWEEN_OPENINGS: Duration = Duration::from_secs(1);

/// The longest address kept of a refusal, in bytes.
const REFUSED_LEN: usize = 2 * 1024;

/// What becomes of a navigation.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Verdict {
    Go(NavigationId, PageChannel),
    /// It is for the user's browser.
    Elsewhere(HttpUrl),
    Refused {
        address: Rc<str>,
        /// It is what the application asked for, or where its server sent it on to.
        is_own: bool,
    },
    /// The application asked for it and gave it up since: nobody is told.
    GivenUp,
    /// A text would be asked for again, which engines reload as an empty page. It stays, and
    /// nobody is told.
    StaysAsItIs,
}

/// How many of its questions an engine may owe: older ones are forgotten.
const MAX_HANDED: usize = 16;

/// A target the engine was handed.
#[derive(Debug)]
struct HandedTarget {
    target: PageTarget,
    /// The application asks for it no more, and for nothing in its place.
    is_given_up: bool,
}

/// Where one page may go, from its making to its end.
#[derive(Debug)]
pub(super) struct Passage {
    rules: Rc<WebPageRules>,
    /// The origins the application asked for and those its servers sent it on to. It only grows, so
    /// that going back never leads to a page that is refused.
    asked_for: BTreeSet<Box<str>>,
    /// The application asked for a text once, which may be in the page's history.
    has_shown_text: bool,
    target: PageTarget,
    /// The engine asked about the target.
    is_taken: bool,
    /// What the engine was handed and did not ask about yet, the oldest first. It asks in the middle
    /// of the call or turns later, in this order, and about one it dropped never.
    handed_targets: VecDeque<HandedTarget>,
    last: NavigationId,
    /// The application's navigation, until its document came.
    own: Option<NavigationId>,
    /// The one of the last link the user pressed.
    pressed: Option<NavigationId>,
    opened_at: Option<Instant>,
}

impl Passage {
    pub(super) fn new(target: PageTarget, rules: Rc<WebPageRules>) -> Self {
        let mut passage = Self {
            rules,
            asked_for: BTreeSet::new(),
            has_shown_text: false,
            target: PageTarget::Text("".into()),
            is_taken: false,
            handed_targets: VecDeque::new(),
            last: NavigationId::default(),
            own: None,
            pressed: None,
            opened_at: None,
        };
        passage.aim(target);
        passage
    }

    pub(super) fn rules(&self) -> &Rc<WebPageRules> {
        &self.rules
    }

    pub(super) fn is_taken(&self) -> bool {
        self.is_taken
    }

    /// The application asked for a text last.
    pub(super) fn aims_at_a_text(&self) -> bool {
        matches!(self.target, PageTarget::Text(_))
    }

    /// The last navigation there was.
    pub(super) fn last(&self) -> NavigationId {
        self.last
    }

    /// The application asks for `target`.
    pub(super) fn aim(&mut self, target: PageTarget) {
        match &target {
            PageTarget::Address(address) => {
                self.asked_for.insert(address.origin().into());
            }
            PageTarget::Text(_) => self.has_shown_text = true,
        }
        self.target = target;
        self.aim_again();
    }

    /// The application asks for the same target once more.
    pub(super) fn aim_again(&mut self) {
        self.is_taken = false;
        self.own = None;
    }

    /// The engine is told of the target.
    pub(super) fn hand_over(&mut self) -> &PageTarget {
        if self.handed_targets.len() == MAX_HANDED {
            self.handed_targets.pop_front();
        }
        self.handed_targets.push_back(HandedTarget {
            target: self.target.clone(),
            is_given_up: false,
        });
        &self.target
    }

    /// The application gave up what it asked for: no origin its server names is let in any more,
    /// and what the engine asks about it still is not to go.
    pub(super) fn give_up(&mut self) {
        self.own = None;
        for handed_target in &mut self.handed_targets {
            handed_target.is_given_up = true;
        }
    }

    /// Another engine is to show the target, and was handed nothing.
    pub(super) fn restart_for_new_engine(&mut self) {
        self.aim_again();
        self.handed_targets.clear();
    }

    /// Takes the question about the oldest target that `is_asked` from what the engine was handed.
    /// Answers whether the application asks for such a one still, `None` where there was none.
    fn claim(&mut self, is_asked: impl Fn(&PageTarget) -> bool) -> Option<bool> {
        let at = (self.handed_targets.iter())
            .position(|handed_target| is_asked(&handed_target.target))?;
        let is_wanted = (self.handed_targets.iter())
            .any(|handed_target| !handed_target.is_given_up && is_asked(&handed_target.target));
        self.handed_targets.drain(..=at);
        Some(is_wanted)
    }

    /// Lets `navigation` of the target's go on.
    fn accept_navigation(&mut self, navigation: NavigationId) {
        self.is_taken = true;
        self.own = Some(navigation);
    }

    /// The document of `navigation` came, or none will.
    pub(super) fn settled(&mut self, navigation: NavigationId) {
        self.own = self.own.filter(|own| *own != navigation);
    }

    /// The origin `named` by the engine, if what it says is heard.
    pub(super) fn hears(&self, named: &str) -> Option<Box<str>> {
        self.rules.hears_origin(named)
    }

    /// Decides on a navigation. `now` is for how often the browser may be opened; without one
    /// there is no browser.
    pub(super) fn ask(&mut self, to: GoingTo<'_>, by: GoingBy, now: Option<Instant>) -> Verdict {
        let text = match to {
            GoingTo::Address(text) => text,
            GoingTo::Text if self.has_shown_text && by == GoingBy::History => {
                return Verdict::Go(self.next(), PageChannel::Closed);
            }
            GoingTo::Text if by == GoingBy::Other => {
                let is_text = |target: &PageTarget| matches!(target, PageTarget::Text(_));
                match self.claim(is_text) {
                    None => return refused("about:blank", false),
                    Some(false) => return Verdict::GivenUp,
                    Some(true) => {}
                }
                let navigation = self.next();
                if is_text(&self.target) {
                    self.accept_navigation(navigation);
                }
                return Verdict::Go(navigation, PageChannel::Closed);
            }
            // The user's, from the engine's menu, or the application's at a text it went back to.
            GoingTo::Text if self.has_shown_text && by == GoingBy::Reload => {
                return Verdict::StaysAsItIs;
            }
            GoingTo::Text => return refused("about:blank", false),
        };
        let (redirected, is_own, is_a_pressed_link) = match by {
            GoingBy::Redirect(of) => (Some(of), self.own == Some(of), self.pressed == Some(of)),
            GoingBy::Link { pressed } => (None, false, pressed),
            GoingBy::Form | GoingBy::History | GoingBy::Reload | GoingBy::Other => {
                (None, false, false)
            }
        };
        let Ok(address) = HttpUrl::try_new(text) else {
            return refused(text, is_own);
        };
        let is_asked =
            |target: &PageTarget| matches!(target, PageTarget::Address(own) if *own == address);
        let claimed = (by == GoingBy::Other)
            .then(|| self.claim(is_asked))
            .flatten();
        if claimed == Some(false) {
            return Verdict::GivenUp;
        }
        let is_the_target = claimed.is_some() && is_asked(&self.target);
        if is_own {
            self.asked_for.insert(address.origin().into());
        }
        let origin = address.origin();
        let is_allowed = self.rules.anywhere
            || self.asked_for.contains(origin)
            || self.rules.allows.contains(origin);
        if !is_allowed {
            let opens = now.filter(|now| {
                is_a_pressed_link
                    && (self.opened_at)
                        .is_none_or(|at| now.saturating_duration_since(at) >= BETWEEN_OPENINGS)
            });
            if opens.is_none() {
                return refused(text, false);
            }
            self.opened_at = opens;
            return Verdict::Elsewhere(address);
        }
        let channel = if self.rules.hears.contains(origin) {
            PageChannel::Open
        } else {
            PageChannel::Closed
        };
        let navigation = redirected.unwrap_or_else(|| self.next());
        if is_the_target {
            self.accept_navigation(navigation);
        }
        if is_a_pressed_link {
            self.pressed = Some(navigation);
        }
        Verdict::Go(navigation, channel)
    }

    fn next(&mut self) -> NavigationId {
        // A page that navigates a billion times a second gets there in five hundred years.
        self.last = NavigationId(self.last.0 + 1);
        self.last
    }
}

fn refused(address: &str, is_own: bool) -> Verdict {
    let kept = address.floor_char_boundary(REFUSED_LEN);
    Verdict::Refused {
        address: address[..kept].into(),
        is_own,
    }
}
