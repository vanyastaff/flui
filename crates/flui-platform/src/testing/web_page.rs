//! The double of the system's engine of web pages (ADR-0154 §10, ADR-0597 §4).

#[cfg(not(target_arch = "wasm32"))]
pub(super) mod conformance;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::geometry::{Point, Size};

use crate::http::HttpUrl;
use crate::native_view::{FocusSide, NativeViewEvents, NativeViewMessage, NativeViewMounting};
use crate::web_page::{
    EngineEnd, EnginePage, GoingBy, GoingTo, NavigationDecision, NavigationEnd, NavigationId,
    PageFacts, PageStep, PageTarget, WebContent, WebPageEngine,
};
use crate::{EngineValue, Unsupported};

/// What a [`ScriptedPage`] was asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PageCall {
    /// [`EnginePage::go`].
    Go(PageTarget),
    /// [`EnginePage::step`].
    Step(PageStep),
    /// [`EnginePage::place`] into a container.
    Placed,
    /// [`EnginePage::place`] nowhere.
    Rested,
    /// [`EnginePage::labelled`].
    Labelled(String),
    /// [`EnginePage::focus`].
    Focused(FocusSide),
    /// [`EnginePage::unfocus`].
    Unfocused,
    /// The page was dropped.
    Dropped,
}

/// An engine without a system. Each page it makes has no content and a history, is there at once
/// and goes where it is told; a test does the rest by the page's [`ScriptedPage`].
///
/// Cheap to clone; clones are one engine, so a test keeps one and hands another to the provider.
#[derive(Clone, Debug, Default)]
pub struct ScriptedEngine {
    shared: Rc<Shared>,
}

#[derive(Debug, Default)]
struct Shared {
    /// Its pages are made as the test says so.
    is_slow: Cell<bool>,
    /// It is told nowhere where a page goes.
    is_blind: Cell<bool>,
    /// It asks where a page goes as the test says so.
    is_late: Cell<bool>,
    refuses: Cell<Option<Unsupported>>,
    panics: Cell<bool>,
    /// Where a server sends on who asks for an address.
    redirects: RefCell<Vec<(&'static str, &'static str)>>,
    pages: RefCell<Vec<ScriptedPage>>,
}

impl ScriptedEngine {
    /// An engine that makes every page at once.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Its pages are there only after [`ScriptedPage::finish_opening`].
    #[must_use]
    pub fn slow(self) -> Self {
        self.shared.is_slow.set(true);
        self
    }

    /// It cannot say where a page goes, as a browser's frame.
    #[must_use]
    pub fn blind(self) -> Self {
        self.shared.is_blind.set(true);
        self
    }

    /// It asks about what it was told to load only as the test has it [begin](ScriptedPage::begin_navigation),
    /// as WebKit does turns later.
    #[must_use]
    pub fn late(self) -> Self {
        self.shared.is_late.set(true);
        self
    }

    /// It makes no page, for this reason.
    #[must_use]
    pub fn refusing(self, why: Unsupported) -> Self {
        self.shared.refuses.set(Some(why));
        self
    }

    /// The server at `address` answers with a redirect to `next`.
    #[must_use]
    pub fn redirecting(self, address: &'static str, next: &'static str) -> Self {
        self.shared.redirects.borrow_mut().push((address, next));
        self
    }

    /// The next call of a page of its panics.
    pub fn panic_next(&self) {
        self.shared.panics.set(true);
    }

    /// The pages it made, the first one first.
    #[must_use]
    pub fn pages(&self) -> Vec<ScriptedPage> {
        self.shared.pages.borrow().clone()
    }

    /// The page it made last.
    ///
    /// # Panics
    /// If it made none.
    #[must_use]
    #[track_caller]
    pub fn page(&self) -> ScriptedPage {
        let last = self.shared.pages.borrow().last().cloned();
        last.expect("the engine was asked for a page")
    }
}

impl WebPageEngine for ScriptedEngine {
    fn asks_where_a_page_goes(&self) -> bool {
        !self.shared.is_blind.get()
    }

    fn open(&self, end: EngineEnd) -> Box<dyn EnginePage> {
        let page = ScriptedPage(Rc::new(Record {
            engine: Rc::clone(&self.shared),
            end,
            calls: RefCell::default(),
            view: RefCell::default(),
            history: RefCell::default(),
            at: Cell::new(0),
        }));
        self.shared.pages.borrow_mut().push(page.clone());
        if let Some(why) = self.shared.refuses.get() {
            page.0.end.refused(why);
        } else if !self.shared.is_slow.get() {
            page.0.end.made();
        }
        Box::new(PageHandle(page))
    }
}

/// A page of a [`ScriptedEngine`]: what it was asked for, and what a test has it do.
#[derive(Clone, Debug)]
pub struct ScriptedPage(Rc<Record>);

#[derive(Debug)]
struct Record {
    engine: Rc<Shared>,
    end: EngineEnd,
    calls: RefCell<Vec<PageCall>>,
    view: RefCell<Option<NativeViewEvents>>,
    history: RefCell<Vec<WebContent>>,
    /// How many of the history's pages stand before the shown one.
    at: Cell<usize>,
}

impl ScriptedPage {
    /// What it was asked for since the last call.
    #[must_use]
    pub fn take_calls(&self) -> Vec<PageCall> {
        self.0.calls.take()
    }

    /// The page's end, for a report this double has no word for.
    #[must_use]
    pub fn end(&self) -> &EngineEnd {
        &self.0.end
    }

    /// The slow engine has made it.
    pub fn finish_opening(&self) {
        self.0.end.made();
    }

    /// The user presses a link to `address`.
    pub fn press_link(&self, address: &str) -> NavigationDecision {
        self.navigate(address, GoingBy::Link { pressed: true })
    }

    /// The main frame goes to `address`, and on to where its server sends it, and is there, if it
    /// may. The answer is that of the last question.
    pub fn navigate(&self, address: &str, by: GoingBy) -> NavigationDecision {
        let answer = self.begin_navigation(address, by);
        let NavigationDecision::Go(navigation, _) = answer else {
            return answer;
        };
        let redirects = self.0.engine.redirects.borrow().clone();
        let next = redirects.iter().find(|(from, _)| *from == address);
        let Some((_, next)) = next else {
            self.finish_navigation(navigation, address);
            return answer;
        };
        let to = GoingTo::Address(next);
        let answer = self.0.end.may_go(to, GoingBy::Redirect(navigation));
        if let NavigationDecision::Go(navigation, _) = answer {
            self.finish_navigation(navigation, next);
        } else {
            // An engine says of what was held back that it did not come.
            let end = NavigationEnd::Failed("cancelled");
            self.0.end.ended(navigation, end);
        }
        answer
    }

    /// The main frame asks for `address` and, if it may go there, is on its way.
    #[must_use]
    pub fn begin_navigation(&self, address: &str, by: GoingBy) -> NavigationDecision {
        let answer = self.0.end.may_go(GoingTo::Address(address), by);
        if let NavigationDecision::Go(navigation, _) = answer {
            self.0.end.began(navigation);
        }
        answer
    }

    /// `navigation` ends at `address`.
    ///
    /// # Panics
    /// For what is no web address.
    #[track_caller]
    pub fn finish_navigation(&self, navigation: NavigationId, address: &str) {
        let address = HttpUrl::try_new(address).expect("a web address");
        self.push_history(navigation, WebContent::Address(address));
    }

    /// `text` comes from the main frame, whose engine calls it `origin`.
    pub fn post_message(&self, origin: &str, text: &str) {
        self.0.end.heard(origin, text);
    }

    fn push_history(&self, navigation: NavigationId, web_content: WebContent) {
        let kept = self.0.history.borrow().len().min(self.0.at.get() + 1);
        self.0.history.borrow_mut().truncate(kept);
        self.0.history.borrow_mut().push(web_content);
        self.0.at.set(self.0.history.borrow().len() - 1);
        self.report_shown(navigation);
    }

    /// The document of `navigation` is the one of the history now.
    fn report_shown(&self, navigation: NavigationId) {
        self.0.end.committed(navigation);
        let mut facts = PageFacts::never();
        if !self.0.engine.is_blind.get() {
            let (history, at) = (self.0.history.borrow(), self.0.at.get());
            facts.shown = EngineValue::Is(history[at].clone());
            facts.title = EngineValue::Is(match &history[at] {
                WebContent::Address(address) => address.path_and_query().into(),
                WebContent::Text => "".into(),
            });
            facts.can_go_back = EngineValue::Is(at > 0);
            facts.can_go_forward = EngineValue::Is(at + 1 < history.len());
        }
        self.0.end.facts(facts);
        self.0.end.ended(navigation, NavigationEnd::Finished);
        let view = self.0.view.borrow().clone();
        if let Some(view) = view {
            view.ready();
        }
    }

    fn step_to(&self, at: Option<usize>, by: GoingBy) {
        let web_content = at.and_then(|at| self.0.history.borrow().get(at).cloned());
        let (Some(at), Some(web_content)) = (at, web_content) else {
            return;
        };
        let to = match &web_content {
            WebContent::Address(address) => GoingTo::Address(address.as_str()),
            WebContent::Text => GoingTo::Text,
        };
        if let NavigationDecision::Go(navigation, _) = self.0.end.may_go(to, by) {
            self.0.end.began(navigation);
            self.0.at.set(at);
            self.report_shown(navigation);
        }
    }

    fn called(&self, call: PageCall) {
        self.0.calls.borrow_mut().push(call);
        assert!(!self.0.engine.panics.take(), "the scripted engine panics");
    }
}

/// The page the engine's end is handed.
struct PageHandle(ScriptedPage);

impl EnginePage for PageHandle {
    fn go(&self, to: &PageTarget) {
        self.0.called(PageCall::Go(to.clone()));
        match to {
            _ if self.0.0.engine.is_late.get() => {}
            PageTarget::Address(address) => {
                self.0.navigate(address.as_str(), GoingBy::Other);
            }
            PageTarget::Text(_) => {
                let answer = self.0.0.end.may_go(GoingTo::Text, GoingBy::Other);
                if let NavigationDecision::Go(navigation, _) = answer {
                    self.0.0.end.began(navigation);
                    self.0.push_history(navigation, WebContent::Text);
                }
            }
        }
    }

    fn step(&self, step: PageStep) {
        self.0.called(PageCall::Step(step));
        let at = self.0.0.at.get();
        match step {
            PageStep::Back => self.0.step_to(at.checked_sub(1), GoingBy::History),
            PageStep::Forward => self.0.step_to(at.checked_add(1), GoingBy::History),
            PageStep::Reload => self.0.step_to(Some(at), GoingBy::Reload),
            PageStep::Stop => {}
        }
    }

    fn place(&self, at: Option<NativeViewMounting>) {
        let call = if at.is_some() {
            PageCall::Placed
        } else {
            PageCall::Rested
        };
        let view = at.map(|mounting| mounting.events);
        self.0.0.view.replace(view.clone());
        self.0.called(call);
        if let Some(view) = view.filter(|_| !self.0.0.history.borrow().is_empty()) {
            view.ready();
        }
    }

    fn resized(&self, _size: Size<f64>, _scale: f64) {}

    fn moved(&self, _origin: Point<f64>) {}

    fn labelled(&self, label: &str) {
        self.0.called(PageCall::Labelled(label.to_owned()));
    }

    fn focus(&self, from: FocusSide) {
        self.0.called(PageCall::Focused(from));
    }

    fn unfocus(&self) {
        self.0.called(PageCall::Unfocused);
    }

    fn message(&self, _message: &NativeViewMessage) -> Option<isize> {
        None
    }
}

impl Drop for PageHandle {
    fn drop(&mut self) {
        self.0.0.calls.borrow_mut().push(PageCall::Dropped);
    }
}
