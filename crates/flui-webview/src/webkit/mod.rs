//! Pages in the web views of `WebKit`, on macOS and iOS.
//!
//! `WebKit` has no switch for much of what a page may not do. What it asks its
//! [delegates](delegate) about is refused there, and the rest is kept from the page by a script
//! that runs before its own (`limits`).

#![expect(
    unsafe_code,
    reason = "WebKit is reached through Objective-C messages, each on the main thread"
)]

mod delegate;
mod going;
mod limits;
#[cfg(target_os = "macos")]
mod menu;
mod view;
mod words;

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use flui_platform::EngineValue;
use flui_platform::http::HttpUrl;
use flui_platform::native_view::{FocusSide, NativeViewEvents, NativeViewMounting};
use flui_platform::web_page::{
    EngineEnd, EnginePage, GoingBy, GoingTo, NavigationDecision, NavigationEnd, NavigationId,
    PageFacts, PageStep, PageTarget, WebContent, WebPageEngine,
};
use objc2::rc::Retained;
use objc2::runtime::NSObjectProtocol as _;
use objc2::{MainThreadMarker, msg_send, sel};
use objc2_foundation::{
    NSError, NSHTTPURLResponse, NSString, NSURLErrorCancelled, NSURLErrorDomain, ns_string,
};
use objc2_web_kit::{
    WKNavigation, WKNavigationAction, WKNavigationResponse, WKNavigationType, WKScriptMessage,
    WKUserContentController,
};

use crate::orders::Orders;
use delegate::Delegate;
use going::{Began, Going, Of, Question};
use view::{Container, WKWebView};
use words::TEXT;

/// The name a page speaks to the application by: `webkit.messageHandlers.flui`.
const CHANNEL: &str = "flui";

/// `WebKitErrorFrameLoadInterruptedByPolicyChange` of `WebKitErrorDomain`: what was refused or was
/// no page.
const INTERRUPTED: isize = 102;

/// Pages in `WebKit`'s web views.
#[derive(Debug)]
pub(crate) struct WebKit {
    main: MainThreadMarker,
    /// The pages keep no cookies past their end: an application without an identifier has no place
    /// of its own for them.
    is_private: bool,
}

impl WebKit {
    pub(crate) fn new(main: MainThreadMarker, is_private: bool) -> Self {
        Self { main, is_private }
    }
}

impl WebPageEngine for WebKit {
    fn asks_where_a_page_goes(&self) -> bool {
        true
    }

    fn open(&self, end: EngineEnd) -> Box<dyn EnginePage> {
        let page = Rc::new_cyclic(|page| Page::new(self, end, page));
        page.end.made();
        Box::new(WebKitPage(page))
    }
}

/// What `WebKit` calls a navigation, or nothing for one without a word.
type Named = Option<Retained<WKNavigation>>;

struct Page {
    end: EngineEnd,
    web: Retained<WKWebView>,
    delegate: Retained<Delegate>,
    /// What the page speaks through, where some origin of it is heard.
    channel: Option<Retained<WKUserContentController>>,
    /// Of the container it is in; `None` while it rests.
    events: RefCell<Option<NativeViewEvents>>,
    orders: RefCell<Orders>,
    going: RefCell<Going<Named, NavigationId>>,
    /// The address of what is shown: `WebKit` names what is on its way as soon as it is asked for.
    shown: RefCell<Option<String>>,
    /// It was told to go back or forward, and `WebKit` did not say yet where that leads.
    steps: Cell<bool>,
    /// There is something to see.
    is_painted: Cell<bool>,
}

/// The page goes with this.
struct WebKitPage(Rc<Page>);

impl Drop for WebKitPage {
    fn drop(&mut self) {
        let page = &self.0;
        page.web.forget(&page.delegate);
        page.web.stopLoading();
        if let Some(channel) = &page.channel {
            // SAFETY: a call on an object of the main thread.
            unsafe { channel.removeScriptMessageHandlerForName(&NSString::from_str(CHANNEL)) };
        }
        page.web.removeFromSuperview();
    }
}

impl Page {
    fn new(engine: &WebKit, end: EngineEnd, this: &Weak<Self>) -> Self {
        let delegate = Delegate::new(engine.main, this.clone());
        let configuration = limits::configuration(engine.main, engine.is_private);
        let is_heard = end.rules().is_some_and(|rules| rules.hears_some());
        let channel = is_heard.then(|| {
            // SAFETY: calls on objects of the main thread. The controller holds the delegate until
            // the page goes, and the delegate holds nothing.
            unsafe {
                let channel = configuration.userContentController();
                let name = NSString::from_str(CHANNEL);
                channel.addScriptMessageHandler_name(delegate.as_handler(), &name);
                channel
            }
        });
        let web = limits::view(engine.main, &configuration);
        web.tell(&delegate);
        Self {
            end,
            web,
            delegate,
            channel,
            events: RefCell::default(),
            orders: RefCell::default(),
            going: RefCell::default(),
            shown: RefCell::default(),
            steps: Cell::default(),
            is_painted: Cell::default(),
        }
    }

    /// Whether `action` may go on. `false` is the last word of it, `true` may be taken back once
    /// `WebKit` says what it was of ([`going`]).
    fn may_act(&self, action: &WKNavigationAction) -> bool {
        // SAFETY: getters of an object of the main thread, each newer than the oldest system asked
        // for first.
        let (target, is_a_download) = unsafe {
            let is_a_download = action.respondsToSelector(sel!(shouldPerformDownload))
                && action.shouldPerformDownload();
            (action.targetFrame(), is_a_download)
        };
        if is_a_download {
            return false;
        }
        let (uri, by) = (uri_of(action), begun_by(action));
        let Some(target) = target else {
            // The window is asked for next, but for one of no web address: an application's own
            // is opened, and the system's store installs what it names.
            return HttpUrl::try_new(&uri).is_ok() || self.asks(GoingTo::Address(&uri), by);
        };
        // SAFETY: as above.
        if !unsafe { target.isMainFrame() } {
            // What frames do is the page's own matter, as long as it is a page.
            return words::is_a_frames(&uri);
        }
        self.steps.set(false);
        if by == GoingBy::Reload && self.shows_a_text() && is_a_text(&uri) {
            return self.asks(GoingTo::Text, by);
        }
        if let Some(by) = self.ordered(&uri) {
            let to = if uri == TEXT {
                GoingTo::Text
            } else {
                GoingTo::Address(&uri)
            };
            return self.asks(to, by);
        }
        let is_a_place =
            (self.shown.borrow().as_deref()).is_some_and(|shown| going::is_a_place_in(shown, &uri));
        if is_a_place && matches!(by, GoingBy::Link { .. } | GoingBy::Other) {
            // `WebKit` asks about a place in the same document too, and the contract does not. The
            // same words are of a server that sends on to where the page is, which it may.
            return true;
        }
        let navigation = navigation_of(action);
        let of = self.going.borrow().asked_about(navigation.as_ref());
        match of {
            Of::Another => self.asks(GoingTo::Address(&uri), by),
            Of::SentOn(from) => self.goes_on(navigation.flatten(), from, &uri),
            Of::Unknown => {
                self.going.borrow_mut().keep_question(Question { uri, by });
                true
            }
        }
    }

    fn ordered(&self, uri: &str) -> Option<GoingBy> {
        self.orders.borrow_mut().take(uri, uri == TEXT)
    }

    /// Whether another navigation than the one on its way may go `to`.
    fn asks(&self, to: GoingTo<'_>, by: GoingBy) -> bool {
        let NavigationDecision::Go(number, _) = self.end.may_go(to, by) else {
            return false;
        };
        let uri = match to {
            GoingTo::Address(uri) => uri,
            GoingTo::Text => TEXT,
        };
        self.going.borrow_mut().may_go(uri.to_owned(), number);
        true
    }

    /// Whether `this`, which was `from`, may go where its server sent it on to. It is over if not.
    fn goes_on(&self, this: Named, from: NavigationId, uri: &str) -> bool {
        let asked = self
            .end
            .may_go(GoingTo::Address(uri), GoingBy::Redirect(from));
        if let NavigationDecision::Go(number, _) = asked {
            (self.going.borrow_mut()).record_navigation(this, number, uri.to_owned());
            self.end.began(number);
            true
        } else {
            self.going.borrow_mut().finish(&this);
            self.end.ended(from, NavigationEnd::GivenUp);
            false
        }
    }

    fn on_navigation_started(&self, navigation: Option<&WKNavigation>) {
        let this = named(navigation);
        let (began, before) = self.going.borrow_mut().began(&this);
        let (number, uri) = match began {
            Began::Asked { number, uri } => (Some(number), uri),
            Began::Unasked(Question { uri, by }) => (self.ask_late(&uri, by), uri),
            Began::Unheard => {
                let uri = self.web.uri();
                (self.ask_late(&uri, GoingBy::Other), uri)
            }
        };
        if let Some(number) = number {
            self.going.borrow_mut().record_navigation(this, number, uri);
            self.end.began(number);
        } else {
            self.web.stopLoading();
            if let Some(before) = before {
                self.end.ended(before, NavigationEnd::GivenUp);
            }
        }
    }

    /// The number of a navigation that began before it was asked about, if it may go on.
    fn ask_late(&self, uri: &str, by: GoingBy) -> Option<NavigationId> {
        match self.end.may_go(GoingTo::Address(uri), by) {
            NavigationDecision::Go(number, _) => Some(number),
            NavigationDecision::Stay => None,
        }
    }

    fn on_navigation_redirected(&self, navigation: Option<&WKNavigation>) {
        let this = named(navigation);
        let sent = self.going.borrow_mut().record_redirect(&this);
        if let Some((from, Question { uri, .. })) = sent
            && !self.goes_on(this, from, &uri)
        {
            self.web.stopLoading();
        }
    }

    fn on_navigation_committed(&self, navigation: Option<&WKNavigation>) {
        let page = self.going.borrow_mut().commit(&named(navigation));
        // By `WebKit` the page is already where the application asked it to go since.
        let (page, uri) =
            page.map_or_else(|| (None, self.web.uri()), |(page, uri)| (Some(page), uri));
        self.shown.replace(Some(uri));
        if let Some(page) = page {
            self.end.committed(page);
        }
        self.tell_facts();
        let this = Weak::clone(self.delegate.page());
        self.web.once_read(move || {
            if let Some(page) = this.upgrade() {
                page.on_painted();
            }
        });
    }

    fn on_navigation_finished(&self, navigation: Option<&WKNavigation>) {
        self.on_painted();
        self.finish_navigation(navigation, NavigationEnd::Finished);
    }

    fn on_navigation_failed(&self, navigation: Option<&WKNavigation>, error: &NSError) {
        // SAFETY: a constant of the framework's.
        let is_a_loaders = *error.domain() == *unsafe { NSURLErrorDomain };
        let code = error.code();
        let is_given_up = is_a_loaders && code == NSURLErrorCancelled
            || *error.domain() == *ns_string!("WebKitErrorDomain") && code == INTERRUPTED;
        let words = error.localizedDescription().to_string();
        let end = if is_given_up {
            NavigationEnd::GivenUp
        } else {
            NavigationEnd::Failed(&words)
        };
        self.finish_navigation(navigation, end);
    }

    fn finish_navigation(&self, navigation: Option<&WKNavigation>, end: NavigationEnd<'_>) {
        let page = self.going.borrow_mut().finish(&named(navigation));
        if let Some(page) = page {
            self.end.ended(page, end);
        }
        self.tell_facts();
    }

    /// A window the page asked for is a navigation of the main frame. It is asked about before it
    /// takes the place of one on its way, and again as it begins.
    fn window(&self, action: &WKNavigationAction) {
        let uri = uri_of(action);
        let by = match begun_by(action) {
            // One by a script, and never the application's own.
            GoingBy::Other => GoingBy::Link { pressed: false },
            by => by,
        };
        let may_go = self.end.may_go(GoingTo::Address(&uri), by);
        let (NavigationDecision::Go(..), Ok(address)) = (may_go, HttpUrl::try_new(&uri)) else {
            return;
        };
        // What was typed into a form is not told.
        if by == GoingBy::Form || !self.orders.borrow_mut().window(address, by) {
            return;
        }
        if !self.web.load(&uri) {
            self.orders.borrow_mut().take_back();
        }
    }

    fn on_script_message(&self, said: &WKScriptMessage) {
        // SAFETY: getters of objects of the main thread.
        let (frame, body) = unsafe { (said.frameInfo(), said.body()) };
        // SAFETY: as above.
        if !unsafe { frame.isMainFrame() } {
            return;
        }
        let Some(text) = body.downcast_ref::<NSString>() else {
            return;
        };
        // SAFETY: as above.
        let origin = unsafe {
            let origin = frame.securityOrigin();
            words::origin_of(
                &origin.protocol().to_string(),
                &origin.host().to_string(),
                origin.port(),
            )
        };
        self.end.heard(&origin, &text.to_string());
    }

    fn on_process_ended(&self) {
        self.end.lost("the page's process ended");
    }

    fn on_painted(&self) {
        self.is_painted.set(true);
        let events = self.events.borrow().clone();
        if let Some(events) = events {
            events.ready();
        }
    }

    fn tell_facts(&self) {
        self.refresh_address();
        let mut facts = PageFacts::new();
        if let Some(shown) = &*self.shown.borrow() {
            let address = HttpUrl::try_new(shown);
            facts.shown = EngineValue::Is(address.map_or(WebContent::Text, WebContent::Address));
            facts.title = EngineValue::Is(self.web.name().into());
        }
        facts.can_go_back = EngineValue::Is(if self.shows_a_text() {
            self.web.behind_a_text().is_some()
        } else {
            self.web.canGoBack()
        });
        facts.can_go_forward = EngineValue::Is(self.web.canGoForward());
        self.end.facts(facts);
    }

    /// The page may have changed the address of what is shown by itself.
    fn refresh_address(&self) {
        let mut shown = self.shown.borrow_mut();
        let Some(shown) = &mut *shown else { return };
        let uri = self.web.uri();
        if uri == *shown {
            // A step that led nowhere is over too.
            self.steps.set(false);
            return;
        }
        let is_to_come = self.steps.get()
            || self.going.borrow().is_to_come(&uri)
            || self.orders.borrow().has(&uri, uri == TEXT);
        if !is_to_come || going::is_one_document(shown, &uri) {
            *shown = uri;
        }
    }

    fn go(&self, to: &PageTarget) {
        self.orders.borrow_mut().target(to);
        let (is_going, asked) = match to {
            PageTarget::Address(address) => {
                let address = address.as_str();
                (self.web.load(address), GoingTo::Address(address))
            }
            PageTarget::Text(text) => (self.web.load_text(text), GoingTo::Text),
            _ => (false, GoingTo::Text),
        };
        if is_going {
            return;
        }
        self.orders.borrow_mut().take_back();
        if let NavigationDecision::Go(page, _) = self.end.may_go(asked, GoingBy::Other) {
            self.end.began(page);
            let why = NavigationEnd::Failed("WebKit takes no such address");
            self.end.ended(page, why);
        }
    }

    /// Whether what is shown is a text, which `WebKit` would load as an empty page.
    fn shows_a_text(&self) -> bool {
        self.shown.borrow().as_deref().is_some_and(is_a_text)
    }

    /// Goes back or forward, by `goes`, which tells whether there is a way.
    ///
    /// `WebKit` calls the page by the address it is to come to at once. Where that is a place in
    /// the same document it asks nothing and reports nothing, so the document is asked where it is
    /// once it was sent off.
    fn steps(&self, goes: impl FnOnce(&WKWebView) -> bool) {
        self.steps.set(true);
        if !goes(&self.web) {
            self.steps.set(false);
            return;
        }
        let this = Weak::clone(self.delegate.page());
        self.web.where_it_is(move |uri| {
            // Elsewhere it is on its way to another document, which `WebKit` is to ask about.
            if let Some(page) = this.upgrade()
                && page.web.uri() == uri
            {
                page.steps.set(false);
                page.tell_facts();
            }
        });
    }
}

impl EnginePage for WebKitPage {
    fn go(&self, to: &PageTarget) {
        self.0.go(to);
    }

    fn step(&self, step: PageStep) {
        let page = &self.0;
        match step {
            PageStep::Back if page.shows_a_text() => page.steps(WKWebView::go_behind_a_text),
            PageStep::Back => page.steps(WKWebView::go_back),
            PageStep::Forward => page.steps(WKWebView::go_forward),
            PageStep::Reload if page.shows_a_text() => {}
            PageStep::Reload => page.web.load_again(),
            PageStep::Stop => page.web.stopLoading(),
        }
    }

    fn place(&self, at: Option<NativeViewMounting>) {
        let page = &self.0;
        let Some(mounting) = at else {
            page.events.replace(None);
            page.web.removeFromSuperview();
            page.web.rest_media(true);
            return;
        };
        let Some(container) = mounting.container.get::<Retained<Container>>() else {
            return page.end.lost("the window holds no view of the system's");
        };
        page.web.fill(container);
        page.web.rest_media(false);
        page.events.replace(Some(mounting.events));
        if page.is_painted.get() {
            page.on_painted();
        }
    }

    fn focus(&self, from: FocusSide) {
        self.0.web.take_keyboard(from);
    }
}

/// Whether `uri` is of a text, or of a place in it.
fn is_a_text(uri: &str) -> bool {
    going::is_one_document(uri, TEXT)
}

fn named(navigation: Option<&WKNavigation>) -> Named {
    navigation.map(objc2::Message::retain)
}

/// The navigation `WebKit` says `action` is of, from macOS 27 and iOS 27.
fn navigation_of(action: &WKNavigationAction) -> Option<Named> {
    if !action.respondsToSelector(sel!(mainFrameNavigation)) {
        return None;
    }
    // SAFETY: a getter of the class, which this one has.
    let named: Named = unsafe { msg_send![action, mainFrameNavigation] };
    named.map(Some)
}

fn uri_of(action: &WKNavigationAction) -> String {
    // SAFETY: a getter of an object of the main thread.
    view::uri(unsafe { action.request() }.URL().as_deref())
}

/// What began `action`, if it is of a navigation of its own.
fn begun_by(action: &WKNavigationAction) -> GoingBy {
    // SAFETY: a getter of an object of the main thread.
    match unsafe { action.navigationType() } {
        WKNavigationType::LinkActivated => GoingBy::Link { pressed: true },
        WKNavigationType::FormSubmitted | WKNavigationType::FormResubmitted => GoingBy::Form,
        WKNavigationType::BackForward => GoingBy::History,
        WKNavigationType::Reload => GoingBy::Reload,
        _ => GoingBy::Other,
    }
}

/// Whether a server's answer is something to show, and no file to keep.
fn is_a_page(response: &WKNavigationResponse) -> bool {
    // SAFETY: getters of objects of the main thread.
    let (is_shown, answer) = unsafe { (response.canShowMIMEType(), response.response()) };
    let disposition = (answer.downcast_ref::<NSHTTPURLResponse>()).and_then(|answer| {
        // Its header's name is compared as HTTP does by the framework alone.
        // SAFETY: a getter of the class from macOS 10.15 and iOS 13.
        let has = answer.respondsToSelector(sel!(valueForHTTPHeaderField:));
        has.then(|| answer.valueForHTTPHeaderField(ns_string!("Content-Disposition")))?
    });
    is_shown && !disposition.is_some_and(|value| words::is_an_attachment(&value.to_string()))
}
