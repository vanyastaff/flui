//! A page the application holds: who shows it, which engine has it, and what is owed to either.

use std::cell::{Cell, RefCell, RefMut};
use std::fmt;
use std::rc::{Rc, Weak};

use flui_foundation::geometry::{Point, Size};
use flui_foundation::panic::{FirstPanic, catch, discard_payload, drop_contained};
use flui_foundation::{ChangeNotifier, MonotonicClock, Subscription, SystemClock};

use super::engine::{EngineEnd, EnginePage, NavigationEnd, PageStep, WebPageEngine};
use super::rules::{
    GoingBy, GoingTo, MayGo, NavigationId, PageTarget, Passage, Verdict, WebPageRules,
};
use super::state::{
    Inbox, Loading, PageEngine, PageFacts, PageMessage, PageState, Refusals, Shown, Told,
};
use crate::Unsupported;
use crate::capability::{Capability, CompletionSource};
use crate::http::HttpUrl;
use crate::launch::{ExternalUri, Launcher, Scheme};
use crate::native_view::{
    FocusSide, MountedNativeView, NativeViewError, NativeViewEvents, NativeViewMessage,
    NativeViewMounting, NativeViewSource,
};

/// The capability of web pages: `ctx.capability::<WebPageCapability>()` hands out [`WebPages`].
#[derive(Debug)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a capability marker has no values; it is only ever named"
)]
pub enum WebPageCapability {}

impl Capability for WebPageCapability {
    type Handle = WebPages;
    const NAME: &'static str = "web-page";
}

/// The web pages of an application.
///
/// Cheap to clone; clones share the engine.
#[derive(Clone)]
pub struct WebPages {
    shared: Rc<Pages>,
}

struct Pages {
    engine: Box<dyn WebPageEngine>,
    completions: CompletionSource,
    clock: Rc<dyn MonotonicClock>,
}

impl WebPages {
    /// A handle over `engine`, whose reports settle on the owner `completions` is of.
    #[must_use]
    pub fn new(engine: impl WebPageEngine, completions: CompletionSource) -> Self {
        Self::with_clock(engine, completions, Rc::new(SystemClock))
    }

    /// [`new`](Self::new) whose pages count by `clock` how often they may open the user's browser.
    #[must_use]
    pub fn with_clock(
        engine: impl WebPageEngine,
        completions: CompletionSource,
        clock: Rc<dyn MonotonicClock>,
    ) -> Self {
        Self {
            shared: Rc::new(Pages {
                engine: Box::new(engine),
                completions,
                clock,
            }),
        }
    }

    /// A page that is to show `target` under `rules`. Nothing is loaded, and no engine asked,
    /// before it is first shown.
    ///
    /// A link the user presses to where the page may not go is opened by `browser`; without one it
    /// goes nowhere.
    ///
    /// # Errors
    /// [`TextTooLong`] for a text past [`HeldPage::MAX_TEXT_LEN`].
    pub fn open(
        &self,
        target: PageTarget,
        rules: WebPageRules,
        browser: Option<Launcher>,
    ) -> Result<HeldPage, TextTooLong> {
        check(&target)?;
        Ok(HeldPage(Rc::new(Core {
            pages: Rc::clone(&self.shared),
            browser,
            state: RefCell::new(State::new(Passage::new(target, Rc::new(rules)))),
            is_turn_owed: Cell::new(false),
            changes: ChangeNotifier::new(),
        })))
    }
}

impl fmt::Debug for WebPages {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebPages").finish_non_exhaustive()
    }
}

/// A text is longer than every engine shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error(
    "a text shown as a page has at most {} bytes of UTF-16",
    HeldPage::MAX_TEXT_LEN
)]
#[non_exhaustive]
pub struct TextTooLong;

fn check(target: &PageTarget) -> Result<(), TextTooLong> {
    match target {
        PageTarget::Text(text) if text.encode_utf16().count() * 2 > HeldPage::MAX_TEXT_LEN => {
            Err(TextTooLong)
        }
        PageTarget::Text(_) | PageTarget::Address(_) => Ok(()),
    }
}

/// A page the application holds. It ends with the last clone and the last widget that shows it.
///
/// Owner-thread. It takes a command at any moment: what is asked for before an engine has the page
/// replaces what was asked before it, and the engine is given the last.
#[derive(Clone)]
pub struct HeldPage(Rc<Core>);

impl HeldPage {
    /// The longest text shown as a page, in bytes of UTF-16: the least of the engines'.
    pub const MAX_TEXT_LEN: usize = 2 * 1024 * 1024;

    /// What the page is at this moment.
    #[must_use]
    pub fn state(&self) -> PageState {
        self.0.state.borrow().told()
    }

    /// Shows `target` in the place of what the page shows, or was to show.
    ///
    /// # Errors
    /// [`TextTooLong`] for a text past [`MAX_TEXT_LEN`](Self::MAX_TEXT_LEN), and the page is as it
    /// was.
    pub fn show(&self, target: PageTarget) -> Result<(), TextTooLong> {
        check(&target)?;
        {
            let mut state = self.0.state.borrow_mut();
            state.passage.aim(target);
            state.asks_for_its_target();
        }
        self.0.owe_a_turn();
        Ok(())
    }

    /// Takes a step of the page's own, which a page that no engine has does not take.
    ///
    /// A reload of a text, of what did not come, and of a page whose engine was lost is the
    /// application's target asked for again.
    pub fn step(&self, step: PageStep) {
        let engine = {
            let mut state = self.0.state.borrow_mut();
            match step {
                PageStep::Reload if state.reloads_by_its_target() => {
                    state.passage.aim_again();
                    state.asks_for_its_target();
                    None
                }
                PageStep::Stop => {
                    state.gives_up();
                    state.live_engine()
                }
                PageStep::Back | PageStep::Forward | PageStep::Reload => state.live_engine(),
            }
        };
        if let Some(engine) = engine {
            self.0.contain(&engine, |page| page.step(step));
        }
        self.0.owe_a_turn();
    }

    /// The oldest message the application did not take yet.
    #[must_use]
    pub fn take_message(&self) -> Option<PageMessage> {
        let message = self.0.state.borrow_mut().inbox.take();
        if message.is_some() {
            self.0.changed();
        }
        message
    }

    /// Calls `follow` with the page at the owner's next turn, and at each one after the page
    /// changed, until the subscription is dropped. It holds no page.
    #[must_use = "nothing is followed once it is dropped"]
    pub fn follow(&self, follow: impl Fn(&Self) + 'static) -> Subscription {
        let core = Rc::downgrade(&self.0);
        let following = self.0.changes.listen(Rc::new(move || {
            if let Some(core) = core.upgrade() {
                follow(&Self(core));
            }
        }));
        self.0.changed();
        following
    }

    /// Begins to show the page. The last one that began has it, and the one before gets it back as
    /// that one is dropped, or its window [turns out](PageShowing::went) to show no page.
    #[must_use]
    pub fn showing(&self) -> PageShowing {
        let id = {
            let mut state = self.0.state.borrow_mut();
            state.last_showing += 1;
            let id = state.last_showing;
            state.showings.push(Showing {
                id,
                label: "".into(),
                refused: None,
            });
            state.goes_to_another();
            id
        };
        self.0.changed();
        PageShowing {
            core: Rc::clone(&self.0),
            id,
        }
    }
}

/// Two are equal where one is a clone of the other.
impl PartialEq for HeldPage {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl fmt::Debug for HeldPage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HeldPage").finish_non_exhaustive()
    }
}

/// One who shows a page, a widget, until it is dropped.
#[derive(Debug)]
pub struct PageShowing {
    core: Rc<Core>,
    id: u64,
}

impl PageShowing {
    /// Where the page is to be shown by this one: what makes the native view of it, and which view
    /// of the page's it is. A view is mounted once, so another number asks for another one.
    /// `None` while another one shows the page, or no engine will before the application asks
    /// it for something.
    #[must_use]
    pub fn view(&self) -> Option<(u64, NativeViewSource)> {
        let view = {
            let state = self.core.state.borrow();
            (state.has(self.id) && state.is_to_be_shown()).then_some(state.view)
        };
        view.map(|view| {
            let (core, id) = (Rc::clone(&self.core), self.id);
            let source = NativeViewSource::new(move |mounting| core.mount(id, mounting));
            (view, source)
        })
    }

    /// What assistive technology calls the page while this one shows it. Empty is nothing.
    pub fn label(&self, label: &str) {
        {
            let mut state = self.core.state.borrow_mut();
            let mut showings = state.showings.iter_mut();
            if let Some(own) = showings.find(|showing| showing.id == self.id) {
                own.label = label.into();
            }
        }
        self.core.tell_the_label();
    }

    /// The window lost `view`, a number of [`view`](Self::view), or never made it.
    ///
    /// In a window that has no such views this one shows the page no more: whoever did before
    /// has it back, and where there is nobody else the page is refused, which it says. For any
    /// other reason the page is lost until the application asks it for something, unless it heard
    /// so from its engine.
    pub fn went(&self, view: u64, why: &NativeViewError) {
        {
            let mut state = self.core.state.borrow_mut();
            if !state.has(self.id) || state.view != view || !state.is_to_be_shown() {
                return;
            }
            let why: Rc<str> = match why {
                NativeViewError::Unsupported(why) => return self.refuse(state, *why),
                NativeViewError::Platform(why) => why.as_str().into(),
                NativeViewError::Panicked => "the window lost the view".into(),
            };
            // The window's own word is the reason, so nobody is told of the view.
            let _ = state.lose_engine(PageEngine::Lost(why));
            state.was_lost_in_sight = true;
        }
        self.core.owe_a_turn();
    }

    /// Leaves the page, as it is, to the others that show it.
    fn refuse(&self, mut state: RefMut<'_, State>, why: Unsupported) {
        let mut showings = state.showings.iter_mut();
        if let Some(own) = showings.find(|showing| showing.id == self.id) {
            own.refused = Some(why);
        }
        state.goes_to_another();
        drop(state);
        self.core.changed();
    }
}

impl Drop for PageShowing {
    fn drop(&mut self) {
        let id = self.id;
        {
            let mut state = self.core.state.borrow_mut();
            let had = state.has(id);
            state.showings.retain(|showing| showing.id != id);
            if had {
                state.goes_to_another();
            }
        }
        self.core.changed();
    }
}

/// A page, and what is owed to it at the owner's next turn.
pub(super) struct Core {
    pages: Rc<Pages>,
    browser: Option<Launcher>,
    state: RefCell<State>,
    is_turn_owed: Cell<bool>,
    changes: ChangeNotifier,
}

impl fmt::Debug for Core {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Core").finish_non_exhaustive()
    }
}

/// One who shows a page or waits to.
struct Showing {
    id: u64,
    label: Rc<str>,
    /// Its window shows no page, and why. Who shows the page is another one.
    refused: Option<Unsupported>,
}

/// The page an engine made.
struct Made {
    /// `None` once it ends, which is code of the engine's: what it panics with is contained,
    /// whoever held it last.
    page: Option<Box<dyn EnginePage>>,
    /// Which engine of the page's it is of.
    serial: u64,
}

impl Drop for Made {
    fn drop(&mut self) {
        drop_contained(self.page.take());
    }
}

struct State {
    passage: Passage,
    facts: PageFacts,
    loading: Loading,
    /// The navigation `loading` is of.
    followed: Option<NavigationId>,
    /// No navigation up to this one changes `loading`.
    passed: NavigationId,
    engine: PageEngine,
    /// The page of the engine that `engine` is of.
    page: Option<Rc<Made>>,
    /// Pages of engines that are to be dropped at a turn: one may be inside its own call now.
    gone: Vec<Rc<Made>>,
    /// Which engine the page has: what another one says is not heard.
    serial: u64,
    /// The engine was lost while a view showed it.
    was_lost_in_sight: bool,
    /// The engine is to be told of the target.
    is_go_owed: bool,
    /// An address the user's browser is to open.
    elsewhere: Option<HttpUrl>,
    /// The view the page is in.
    placing: Option<Placing>,
    last_placing: u64,
    /// Who shows the page, the last of them now.
    showings: Vec<Showing>,
    last_showing: u64,
    /// The label the engine was told, an empty one at first.
    label: Rc<str>,
    places: u64,
    /// The number of the native view that shows the page, another one for each who shows it in
    /// turn: the first of them, given it back, may never have heard that it was gone.
    view: u64,
    refusals: Refusals,
    inbox: Inbox,
    /// The listeners are to be told.
    has_changed: bool,
}

struct Placing {
    number: u64,
    events: NativeViewEvents,
}

impl State {
    fn new(passage: Passage) -> Self {
        Self {
            passage,
            facts: PageFacts::new(),
            loading: Loading::Idle,
            followed: None,
            passed: NavigationId::default(),
            engine: PageEngine::None,
            page: None,
            gone: Vec::new(),
            serial: 0,
            was_lost_in_sight: false,
            is_go_owed: false,
            elsewhere: None,
            placing: None,
            last_placing: 0,
            showings: Vec::new(),
            last_showing: 0,
            label: "".into(),
            places: 0,
            view: 0,
            refusals: Refusals::default(),
            inbox: Inbox::default(),
            has_changed: false,
        }
    }

    fn told(&self) -> PageState {
        let refused = self.refused_by_all().map(PageEngine::Refused);
        PageState {
            facts: self.facts.clone(),
            loading: self.loading.clone(),
            engine: refused.unwrap_or_else(|| self.engine.clone()),
            refusals: self.refusals.clone(),
            waiting: self.inbox.waiting(),
            dropped: self.inbox.dropped(),
            places: self.places,
        }
    }

    /// Who has the page: the last that began to show it and can.
    fn shows(&self) -> Option<&Showing> {
        let mut last_first = self.showings.iter().rev();
        last_first.find(|showing| showing.refused.is_none())
    }

    fn has(&self, showing: u64) -> bool {
        self.shows().is_some_and(|shows| shows.id == showing)
    }

    /// Why nobody of those who are to show the page can.
    fn refused_by_all(&self) -> Option<Unsupported> {
        let last = self.showings.last().filter(|_| self.shows().is_none());
        last.and_then(|showing| showing.refused)
    }

    /// Another one shows the page from now on, or the same one anew.
    fn goes_to_another(&mut self) {
        self.view += 1;
        self.places += 1;
    }

    fn is_to_be_shown(&self) -> bool {
        let is_refused = matches!(self.engine, PageEngine::Refused(_) | PageEngine::Unguarded);
        !self.was_lost_in_sight && !is_refused
    }

    fn live_engine(&self) -> Option<Rc<Made>> {
        (self.engine == PageEngine::Live)
            .then(|| self.page.clone())
            .flatten()
    }

    /// The target is to be shown, by another engine where the last was lost.
    fn asks_for_its_target(&mut self) {
        self.is_go_owed = true;
        self.follows_nothing();
        self.loading = Loading::Idle;
        if self.was_lost_in_sight {
            self.was_lost_in_sight = false;
            self.engine = PageEngine::None;
            self.goes_to_another();
        }
        self.has_changed = true;
    }

    fn reloads_by_its_target(&self) -> bool {
        self.live_engine().is_none()
            || !self.passage.is_taken()
            || matches!(self.loading, Loading::Failed(_) | Loading::Refused(_))
            || match self.facts.shown {
                // One that is there by going back may be another than the last.
                Told::Is(Shown::Text) => self.passage.aims_at_a_text(),
                Told::Is(Shown::Address(_)) => false,
                // Nor has an engine anything else to load that shows nothing yet, as the
                // application stopped it, or never tells where the page is.
                Told::NotYet | Told::Never => true,
            }
    }

    /// What is on its way is of no interest, nor what the engine asked for and did not begin.
    fn follows_nothing(&mut self) {
        self.followed = None;
        self.passed = self.passage.last();
    }

    /// Nothing more is told of `navigation`. A later one, which may have been let go already, is.
    fn is_over(&mut self, navigation: NavigationId, loading: Loading) {
        self.passed = self.passed.max(navigation);
        if self.followed.is_none_or(|followed| followed <= navigation) {
            self.followed = None;
            self.loading = loading;
            self.has_changed = true;
        }
    }

    fn gives_up(&mut self) {
        self.is_go_owed = false;
        self.passage.give_up();
        if matches!(self.loading, Loading::Started) {
            self.follows_nothing();
            self.loading = Loading::Idle;
            self.has_changed = true;
        }
    }

    /// The engine's page is there no more. Answers who is to be told that the view went.
    fn lose_engine(&mut self, now: PageEngine) -> Option<NativeViewEvents> {
        self.gone.extend(self.page.take());
        self.label = "".into();
        let placing = self.placing.take();
        self.was_lost_in_sight = placing.is_some() && matches!(now, PageEngine::Lost(_));
        self.engine = now;
        self.places += 1;
        self.facts = PageFacts::new();
        self.follows_nothing();
        self.loading = Loading::Idle;
        self.passage.starts_over();
        self.has_changed = true;
        placing.map(|placing| placing.events)
    }

    /// Whether what engine `serial` says is of the page's own engine.
    fn is_of(&self, serial: u64) -> bool {
        self.serial == serial && matches!(self.engine, PageEngine::Making | PageEngine::Live)
    }
}

/// What a turn of the owner owes.
struct Owed {
    gone: Vec<Rc<Made>>,
    target: Option<(Rc<Made>, PageTarget)>,
    elsewhere: Option<HttpUrl>,
    has_changed: bool,
}

impl Core {
    /// Has the owner run [`turn`](Self::turn) once, at its next turn.
    fn owe_a_turn(self: &Rc<Self>) {
        if self.is_turn_owed.replace(true) {
            return;
        }
        let (at_the_turn, turn) = self.pages.completions.pending::<()>();
        let core = Rc::downgrade(self);
        at_the_turn.on_complete(move |outcome| {
            if let (Ok(()), Some(core)) = (outcome, Weak::upgrade(&core)) {
                core.turn();
            }
        });
        // An owner that has retired runs nothing more, and nobody is there to be told.
        let _ = turn.resolve(());
    }

    fn changed(self: &Rc<Self>) {
        self.state.borrow_mut().has_changed = true;
        self.owe_a_turn();
    }

    fn turn(self: &Rc<Self>) {
        self.is_turn_owed.set(false);
        let owed = {
            let mut state = self.state.borrow_mut();
            let page = state.live_engine().filter(|_| state.is_go_owed);
            let target = page.map(|page| {
                state.is_go_owed = false;
                state.follows_nothing();
                state.loading = Loading::Started;
                state.has_changed = true;
                (page, state.passage.hand_over().clone())
            });
            Owed {
                gone: std::mem::take(&mut state.gone),
                target,
                elsewhere: state.elsewhere.take(),
                has_changed: std::mem::take(&mut state.has_changed),
            }
        };
        drop(owed.gone);
        if let Some((page, target)) = owed.target {
            self.contain(&page, |page| page.go(&target));
        }
        // The browser is opened and the listeners are told, whichever of them panics.
        let mut failure = FirstPanic::new();
        if let (Some(address), Some(browser)) = (owed.elsewhere, &self.browser) {
            let schemes = [Scheme::HTTP, Scheme::HTTPS];
            if let Ok(uri) = ExternalUri::try_new(address.as_str(), &schemes) {
                failure.contain(|| drop(browser.open_uri(&uri)));
            }
        }
        if owed.has_changed {
            failure.contain(|| self.changes.notify_listeners());
        }
        failure.resume();
    }

    /// Runs a call of an engine's page with nothing borrowed. One that panics is lost.
    fn contain<R>(
        self: &Rc<Self>,
        made: &Rc<Made>,
        call: impl FnOnce(&dyn EnginePage) -> R,
    ) -> Option<R> {
        let page = made.page.as_deref()?;
        match catch(|| call(page)) {
            Ok(answer) => Some(answer),
            Err(panic) => {
                discard_payload(panic.into_payload());
                // The page may have another engine by the end of a call that ran a loop.
                self.lost(made.serial, "the engine panicked");
                None
            }
        }
    }

    /// A native view of the page's was mounted for the one `showing` it.
    fn mount(
        self: &Rc<Self>,
        showing: u64,
        mounting: NativeViewMounting,
    ) -> Result<Box<dyn MountedNativeView>, NativeViewError> {
        let (number, engine) = {
            let mut state = self.state.borrow_mut();
            if let PageEngine::Refused(why) = state.engine {
                return Err(why.into());
            }
            if !state.has(showing) || !state.is_to_be_shown() {
                let why = "the page is not to be shown here now".to_owned();
                return Err(NativeViewError::Platform(why));
            }
            state.last_placing += 1;
            let number = state.last_placing;
            state.placing = Some(Placing {
                number,
                events: mounting.events.clone(),
            });
            let is_there = matches!(state.engine, PageEngine::Making | PageEngine::Live);
            let engine = (!is_there).then(|| {
                state.serial += 1;
                state.engine = PageEngine::Making;
                state.is_go_owed = true;
                state.has_changed = true;
                state.serial
            });
            (number, engine)
        };
        if let Some(serial) = engine {
            self.make(serial);
        }
        self.owe_a_turn();
        self.tell_the_label();
        let page = self.state.borrow().page.clone();
        if let Some(page) = page {
            self.contain(&page, |page| page.place(Some(mounting)));
        }
        let engine = self.state.borrow().engine.clone();
        match engine {
            PageEngine::Refused(why) => Err(why.into()),
            PageEngine::Lost(why) => Err(NativeViewError::Platform(why.as_ref().to_owned())),
            PageEngine::Unguarded => Err(unguarded()),
            PageEngine::None | PageEngine::Making | PageEngine::Live => Ok(Box::new(Placed {
                core: Rc::clone(self),
                number,
            })),
        }
    }

    fn make(self: &Rc<Self>, serial: u64) {
        let engine = &self.pages.engine;
        let end = EngineEnd::new(self, serial);
        let is_held = self.rules().goes_anywhere();
        let made = catch(|| {
            if engine.asks_where_a_page_goes() || is_held {
                Some(engine.open(end))
            } else {
                None
            }
        });
        match made {
            Ok(Some(page)) => {
                let page = Rc::new(Made {
                    page: Some(page),
                    serial,
                });
                let mut state = self.state.borrow_mut();
                // It may have been refused or lost before it came.
                if state.is_of(serial) {
                    state.page = Some(page);
                } else {
                    state.gone.push(page);
                }
            }
            Ok(None) => self.ended_engine(serial, PageEngine::Unguarded, &unguarded()),
            Err(panic) => {
                discard_payload(panic.into_payload());
                self.lost(serial, "the engine panicked");
            }
        }
    }

    /// Tells the engine what the one who shows the page calls it, where that is another label.
    fn tell_the_label(self: &Rc<Self>) {
        let told = {
            let mut state = self.state.borrow_mut();
            let label = state.shows().map(|showing| Rc::clone(&showing.label));
            let label = label.filter(|label| state.placing.is_some() && *label != state.label);
            let page = state.page.clone().zip(label);
            page.inspect(|(_, label)| state.label = Rc::clone(label))
        };
        if let Some((page, label)) = told {
            self.contain(&page, |page| page.labelled(&label));
        }
    }

    /// The view `number` of the page is gone.
    fn vacate(self: &Rc<Self>, number: u64) {
        let page = {
            let mut state = self.state.borrow_mut();
            // A window drops its view a frame after the page went to another place.
            if (state.placing.as_ref()).is_none_or(|placing| placing.number != number) {
                return;
            }
            state.placing = None;
            state.page.clone()
        };
        if let Some(page) = page {
            self.contain(&page, |page| page.place(None));
        }
    }

    /// Runs a call of the page's in view `number`, if it is still there.
    fn in_view<R>(
        self: &Rc<Self>,
        number: u64,
        call: impl FnOnce(&dyn EnginePage) -> R,
    ) -> Option<R> {
        let page = {
            let state = self.state.borrow();
            let is_there = (state.placing.as_ref()).is_some_and(|placing| placing.number == number);
            is_there.then(|| state.page.clone()).flatten()
        }?;
        self.contain(&page, call)
    }
}

/// Why a page is shown by no engine that asks nobody where it goes.
fn unguarded() -> NativeViewError {
    let why = "nobody asks here where a page goes, and its rules do not say `anywhere`";
    NativeViewError::Platform(why.to_owned())
}

/// What the engine asks and reports.
impl Core {
    pub(super) fn rules(&self) -> Rc<WebPageRules> {
        Rc::clone(self.state.borrow().passage.rules())
    }

    pub(super) fn made(self: &Rc<Self>, serial: u64) {
        {
            let mut state = self.state.borrow_mut();
            if !state.is_of(serial) {
                return;
            }
            state.engine = PageEngine::Live;
        }
        self.changed();
    }

    pub(super) fn refused(self: &Rc<Self>, serial: u64, why: Unsupported) {
        self.ended_engine(serial, PageEngine::Refused(why), &why.into());
    }

    pub(super) fn lost(self: &Rc<Self>, serial: u64, why: &str) {
        let error = NativeViewError::Platform(why.to_owned());
        self.ended_engine(serial, PageEngine::Lost(why.into()), &error);
    }

    fn ended_engine(self: &Rc<Self>, serial: u64, now: PageEngine, error: &NativeViewError) {
        let view = {
            let mut state = self.state.borrow_mut();
            if !state.is_of(serial) {
                return;
            }
            state.lose_engine(now)
        };
        if let Some(view) = view {
            view.failed(error.clone());
        }
        self.owe_a_turn();
    }

    pub(super) fn may_go(self: &Rc<Self>, serial: u64, to: GoingTo<'_>, by: GoingBy) -> MayGo {
        let now = (self.browser.as_ref()).map(|_| self.pages.clock.now());
        {
            let mut state = self.state.borrow_mut();
            if !state.is_of(serial) {
                return MayGo::Stay;
            }
            let verdict = state.passage.ask(to, by, now);
            // What becomes of the navigation the engine is on, which it will say did not come.
            let loading = match verdict {
                Verdict::Go(navigation, channel) => return MayGo::Go(navigation, channel),
                Verdict::GivenUp | Verdict::StaysAsItIs => return MayGo::Stay,
                Verdict::Elsewhere(address) => {
                    state.elsewhere = Some(address);
                    Loading::Idle
                }
                Verdict::Refused {
                    address,
                    is_own: true,
                } => Loading::Refused(address),
                Verdict::Refused {
                    address,
                    is_own: false,
                } => {
                    state.refusals.count += 1;
                    state.refusals.last = Some(address);
                    Loading::Idle
                }
            };
            if let GoingBy::Redirect(of) = by
                && (state.followed == Some(of) || loading != Loading::Idle)
            {
                state.is_over(of, loading);
            }
            state.has_changed = true;
        }
        self.owe_a_turn();
        MayGo::Stay
    }

    pub(super) fn began(self: &Rc<Self>, serial: u64, navigation: NavigationId) {
        {
            let mut state = self.state.borrow_mut();
            let is_newer =
                navigation > state.passed && state.followed.is_none_or(|of| navigation > of);
            if !state.is_of(serial) || !is_newer {
                return;
            }
            state.followed = Some(navigation);
            state.loading = Loading::Started;
        }
        self.changed();
    }

    pub(super) fn committed(self: &Rc<Self>, serial: u64, navigation: NavigationId) {
        let mut state = self.state.borrow_mut();
        if state.is_of(serial) {
            state.passage.settled(navigation);
        }
    }

    pub(super) fn ended(
        self: &Rc<Self>,
        serial: u64,
        navigation: NavigationId,
        end: NavigationEnd<'_>,
    ) {
        {
            let mut state = self.state.borrow_mut();
            if !state.is_of(serial) {
                return;
            }
            state.passage.settled(navigation);
            if state.followed != Some(navigation) {
                return;
            }
            let loading = match end {
                NavigationEnd::Finished => Loading::Finished,
                NavigationEnd::Failed(why) => Loading::Failed(why.into()),
                NavigationEnd::GivenUp => Loading::Idle,
            };
            state.is_over(navigation, loading);
        }
        self.changed();
    }

    pub(super) fn facts(self: &Rc<Self>, serial: u64, facts: PageFacts) {
        {
            let mut state = self.state.borrow_mut();
            let facts = facts.bounded();
            if !state.is_of(serial) || state.facts == facts {
                return;
            }
            state.facts = facts;
        }
        self.changed();
    }

    pub(super) fn heard(
        self: &Rc<Self>,
        serial: u64,
        origin: &str,
        message: impl FnOnce(Box<str>) -> Option<PageMessage>,
    ) {
        {
            let mut state = self.state.borrow_mut();
            let origin = state.passage.hears(origin).filter(|_| state.is_of(serial));
            let Some(origin) = origin else { return };
            state.inbox.put(|| message(origin));
        }
        self.changed();
    }
}

/// The page in one view of a window's.
struct Placed {
    core: Rc<Core>,
    number: u64,
}

impl MountedNativeView for Placed {
    fn resized(&mut self, size: Size<f64>, scale: f64) {
        (self.core).in_view(self.number, |page| page.resized(size, scale));
    }

    fn moved(&mut self, origin: Point<f64>) {
        self.core.in_view(self.number, |page| page.moved(origin));
    }

    fn focus(&mut self, from: FocusSide) {
        self.core.in_view(self.number, |page| page.focus(from));
    }

    fn unfocus(&mut self) {
        self.core.in_view(self.number, EnginePage::unfocus);
    }

    fn message(&mut self, message: &NativeViewMessage) -> Option<isize> {
        (self.core.in_view(self.number, |page| page.message(message))).flatten()
    }
}

impl Drop for Placed {
    fn drop(&mut self) {
        self.core.vacate(self.number);
    }
}
