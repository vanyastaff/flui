//! A page in Edge's WebView2, which draws into the visual of its container.
//!
//! Edge answers most calls at a later turn of the thread's messages, so a page keeps what it is told
//! before its web view is there. One that rests is under a hidden window of ours, out of sight, muted
//! and suspended: the window it was in may close, and Edge's controller with it.

#![expect(unsafe_code, reason = "Edge's web view is reached through COM")]

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;
use std::time::Instant;

use crate::orders::Orders;
use entry::handler;
use flui_foundation::AppId;
use flui_foundation::geometry::{Point, Size};
use flui_platform::capability::ProviderContext;
use flui_platform::http::HttpUrl;
use flui_platform::native_view::{
    FocusSide, NativeViewEvents, NativeViewMessage, NativeViewMounting,
};
use flui_platform::web_page::{
    EngineEnd, EnginePage, GoingBy, GoingTo, NavigationDecision, NavigationEnd, PageChannel,
    PageFacts, PageStep, PageTarget, WebContent, WebPageCapability, WebPageEngine,
};
use flui_platform::{EngineValue, Unsupported, UnsupportedReason};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_MOUSE_EVENT_KIND, COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS,
    COREWEBVIEW2_MOVE_FOCUS_REASON_NEXT, COREWEBVIEW2_MOVE_FOCUS_REASON_PREVIOUS,
    COREWEBVIEW2_NAVIGATION_KIND, COREWEBVIEW2_NAVIGATION_KIND_BACK_OR_FORWARD,
    COREWEBVIEW2_NAVIGATION_KIND_RELOAD, COREWEBVIEW2_PROCESS_FAILED_KIND,
    COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED,
    COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED, COREWEBVIEW2_WEB_ERROR_STATUS,
    COREWEBVIEW2_WEB_ERROR_STATUS_CANNOT_CONNECT,
    COREWEBVIEW2_WEB_ERROR_STATUS_HOST_NAME_NOT_RESOLVED,
    COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED, COREWEBVIEW2_WEB_ERROR_STATUS_TIMEOUT,
    COREWEBVIEW2_WEB_ERROR_STATUS_UNKNOWN, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT,
    ICoreWebView2, ICoreWebView2_2, ICoreWebView2_3, ICoreWebView2_8,
    ICoreWebView2CompositionController, ICoreWebView2ContentLoadingEventArgs,
    ICoreWebView2Controller, ICoreWebView2Controller3, ICoreWebView2Environment10,
    ICoreWebView2NavigationCompletedEventArgs, ICoreWebView2NavigationCompletedEventArgs2,
    ICoreWebView2NavigationStartingEventArgs, ICoreWebView2NavigationStartingEventArgs3,
    ICoreWebView2NavigationStartingEventHandler, ICoreWebView2NewWindowRequestedEventArgs,
    ICoreWebView2ProcessFailedEventArgs, ICoreWebView2WebMessageReceivedEventArgs,
    ICoreWebView2WebResourceRequestedEventArgs,
};
use webview2_com::{
    AddScriptToExecuteOnDocumentCreatedCompletedHandler, ContentLoadingEventHandler,
    CreateCoreWebView2CompositionControllerCompletedHandler, CursorChangedEventHandler,
    DOMContentLoadedEventHandler, DocumentTitleChangedEventHandler, FocusChangedEventHandler,
    HistoryChangedEventHandler, MoveFocusRequestedEventHandler, NavigationCompletedEventHandler,
    NavigationStartingEventHandler, NewWindowRequestedEventHandler, ProcessFailedEventHandler,
    SourceChangedEventHandler, TrySuspendCompletedHandler, WebMessageReceivedEventHandler,
    WebResourceRequestedEventHandler, take_pwstr,
};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, HWND, POINT, RECT};
use windows::Win32::Graphics::DirectComposition::{IDCompositionDevice, IDCompositionVisual};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::WindowsAndMessaging::{
    HCURSOR, SetCursor, WM_MOUSEFIRST, WM_MOUSELAST, WM_SETCURSOR,
};
use windows::core::{BOOL, Error, HSTRING, IUnknown, Interface as _, PWSTR, Result, w};
use windows_numerics::Matrix3x2;

use kept_back::KeptBack;
use navigation::Navigations;
use runtime::Runtime;

mod entry;
mod kept_back;
mod limits;
mod navigation;
mod runtime;
#[cfg(test)]
mod tests;

/// Pages in Edge's web views.
pub(crate) struct Edge {
    runtime: Rc<Runtime>,
    /// Where the pages keep their cookies.
    folder: Result<HSTRING>,
    /// They keep none past their end: an application without an identifier shares the folder with
    /// others.
    is_private: bool,
}

impl Edge {
    pub(crate) fn new(ctx: &ProviderContext<'_>) -> Self {
        let app = ctx.app_id();
        Self {
            runtime: Rc::clone(&ctx.runtime_local::<Shared>().0),
            folder: runtime::folder(app.as_ref().map_or(runtime::UNNAMED, AppId::as_str)),
            is_private: app.is_none(),
        }
    }

    fn page(&self, end: EngineEnd) -> Rc<Page> {
        let page = Rc::new(Page {
            end,
            runtime: Rc::clone(&self.runtime),
            is_private: self.is_private,
            web: RefCell::default(),
            view: RefCell::default(),
            size: Cell::default(),
            origin: Cell::default(),
            waits_for_focus: Cell::default(),
            is_under_the_mouse: Cell::default(),
            orders: RefCell::default(),
            navigations: RefCell::default(),
            has_shown: Cell::default(),
            shows_an_error: Cell::default(),
            is_painted: Cell::default(),
            is_a_download: Cell::default(),
            kept_back: RefCell::default(),
        });
        let this = Rc::downgrade(&page);
        self.runtime.environment(
            &self.folder,
            Box::new(move |environment| {
                if let Some(page) = this.upgrade() {
                    let asked = environment.and_then(|environment| page.ask(&environment));
                    page.or_ends(asked);
                }
            }),
        );
        page
    }
}

/// The runtime's own share of [`Runtime`], which outlives it in a page.
#[derive(Default)]
struct Shared(Rc<Runtime>);

impl fmt::Debug for Edge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Edge")
            .field("folder", &self.folder)
            .finish_non_exhaustive()
    }
}

impl WebPageEngine for Edge {
    fn asks_where_a_page_goes(&self) -> bool {
        true
    }

    fn open(&self, end: EngineEnd) -> Box<dyn EnginePage> {
        Box::new(EdgePage(self.page(end)))
    }
}

/// The page goes with this.
struct EdgePage(Rc<Page>);

struct Page {
    end: EngineEnd,
    runtime: Rc<Runtime>,
    /// It keeps no cookies past its end.
    is_private: bool,
    /// Edge's web view, once it is there and has its limits.
    web: RefCell<Option<Web>>,
    /// Where it is shown; `None` while it rests.
    view: RefCell<Option<View>>,
    size: Cell<(Size<f64>, f64)>,
    /// Its corner in the window, by which Edge places its menus and the input method's list.
    origin: Cell<Point<f64>>,
    /// The keyboard came before the web view.
    waits_for_focus: Cell<Option<FocusSide>>,
    /// The mouse is over the page, as it was told last.
    is_under_the_mouse: Cell<bool>,
    orders: RefCell<Orders>,
    navigations: RefCell<Navigations>,
    /// A document came, so that a page that names no address shows a text.
    has_shown: Cell<bool>,
    /// Edge's own page of an error is in the place of the page: it has the address of what failed.
    shows_an_error: Cell<bool>,
    /// There is something to see.
    is_painted: Cell<bool>,
    /// What was on its way turned out to be a download.
    is_a_download: Cell<bool>,
    kept_back: RefCell<KeptBack>,
}

#[derive(Clone)]
struct Web {
    composition: ICoreWebView2CompositionController,
    controller: ICoreWebView2Controller,
    core: ICoreWebView2,
}

#[derive(Clone)]
struct View {
    window: HWND,
    device: IDCompositionDevice,
    visual: IDCompositionVisual,
    events: NativeViewEvents,
}

/// The text a call hands out, which is the caller's to free.
fn text(call: impl FnOnce(*mut PWSTR) -> Result<()>) -> Result<String> {
    let mut text = PWSTR::null();
    call(&raw mut text)?;
    Ok(take_pwstr(text))
}

/// The answer a call hands out.
fn answer(call: impl FnOnce(*mut BOOL) -> Result<()>) -> Result<bool> {
    let mut answer = BOOL::default();
    call(&raw mut answer)?;
    Ok(answer.as_bool())
}

impl Page {
    fn web(&self) -> Option<Web> {
        self.web.borrow().clone()
    }

    fn events(&self) -> Option<NativeViewEvents> {
        self.view.borrow().as_ref().map(|view| view.events.clone())
    }

    /// A web view that could not be made, or be held to its limits, is no page.
    fn or_ends(&self, done: Result<()>) {
        let Err(error) = done else { return };
        if error.code() == ERROR_FILE_NOT_FOUND.to_hresult() {
            // Edge's runtime is not installed.
            let why = UnsupportedReason::NotOnThisDevice;
            (self.end).refused(Unsupported::of::<WebPageCapability>(why));
        } else {
            self.end.lost(&error.to_string());
        }
    }

    /// Asks for a web view, under the hidden window.
    fn ask(self: &Rc<Self>, environment: &ICoreWebView2Environment10) -> Result<()> {
        let this = Rc::downgrade(self);
        let made = handler!(
            CreateCoreWebView2CompositionControllerCompletedHandler,
            |asked, made| {
                let made = asked.and_then(|()| made.ok_or_else(Error::empty));
                let page = this.upgrade();
                match (page, made) {
                    (Some(page), made) => {
                        let filled = made.and_then(|made| page.fill(made));
                        page.or_ends(filled);
                    }
                    // Nobody waits for it, and Edge keeps one that is not closed.
                    // SAFETY: a call on an object of this thread, let go of here.
                    (None, Ok(made)) => unsafe {
                        made.cast::<ICoreWebView2Controller>()?.Close()?;
                    },
                    (None, Err(_)) => {}
                }
                Ok(())
            }
        );
        let parking = self.runtime.parking()?;
        // SAFETY: a window of this thread, options that live through the call, and a handler that
        // owns what it holds.
        unsafe {
            let options = environment.CreateCoreWebView2ControllerOptions()?;
            options.SetIsInPrivateModeEnabled(self.is_private)?;
            environment.CreateCoreWebView2CompositionControllerWithOptions(parking, &options, &made)
        }
    }

    /// The web view is there: it gets its limits, and then the page may go.
    fn fill(self: &Rc<Self>, composition: ICoreWebView2CompositionController) -> Result<()> {
        let controller = composition.cast::<ICoreWebView2Controller>()?;
        // SAFETY: a call on an object of this thread.
        let core = unsafe { controller.CoreWebView2()? };
        let web = Web {
            composition,
            controller,
            core,
        };
        // From here on it is closed with the page.
        self.web.replace(Some(web.clone()));
        let this = Rc::downgrade(self);
        limits::set(&web.controller, &web.core, move || {
            if let Some(page) = this.upgrade() {
                page.is_a_download.set(true);
            }
        })?;
        self.follow(&web)?;
        self.sits_in(&web)?;
        let this = Rc::downgrade(self);
        let limited = handler!(
            AddScriptToExecuteOnDocumentCreatedCompletedHandler,
            |added, _| {
                if let Some(page) = this.upgrade() {
                    match added {
                        Ok(()) => page.on_created(&web),
                        Err(error) => page.or_ends(Err(error)),
                    }
                }
                Ok(())
            }
        );
        let web = (self.web()).ok_or_else(Error::empty)?;
        // SAFETY: calls on objects of this thread, and a handler that owns what it holds.
        unsafe {
            (web.controller.cast::<ICoreWebView2Controller3>()?)
                .SetShouldDetectMonitorScaleChanges(false)?;
            let script = HSTRING::from(limits::BEFORE_THE_PAGE);
            (web.core).AddScriptToExecuteOnDocumentCreated(&script, &limited)
        }
    }

    fn on_created(&self, web: &Web) {
        self.end.made();
        self.tell_facts(web);
    }

    /// Has Edge report what the page does and becomes.
    fn follow(self: &Rc<Self>, web: &Web) -> Result<()> {
        /// A handler that hands its page the web view and what Edge says of it, once both are there.
        macro_rules! told {
            ($handler:ident, |$page:ident, $asked:ident| $body:expr) => {{
                let this = Rc::downgrade(self);
                handler!($handler, |_, asked| {
                    match (this.upgrade(), asked) {
                        (Some($page), Some($asked)) => $body,
                        _ => Ok(()),
                    }
                })
            }};
        }
        /// One for a change of what the page is.
        macro_rules! changed {
            ($handler:ident) => {{
                let this = Rc::downgrade(self);
                handler!($handler, |_, _| {
                    if let Some(page) = this.upgrade()
                        && let Some(web) = page.web()
                    {
                        page.tell_facts(&web);
                    }
                    Ok(())
                })
            }};
        }
        let mut token = 0;
        let starts = self.starting();
        let comes = told!(ContentLoadingEventHandler, |page, came| page
            .on_content_loading(&came));
        let paints = told!(DOMContentLoadedEventHandler, |page, _came| {
            page.on_painted();
            Ok(())
        });
        let ends = told!(NavigationCompletedEventHandler, |page, over| page
            .on_navigation_completed(&over));
        let windows = told!(NewWindowRequestedEventHandler, |page, asked| page
            .window(&asked));
        let says = told!(WebMessageReceivedEventHandler, |page, said| page
            .hears(&said));
        let asks = told!(WebResourceRequestedEventHandler, |page, asked| page
            .keeps_back(&asked));
        let fails = told!(ProcessFailedEventHandler, |page, failed| page
            .fails(&failed));
        let focused = told!(FocusChangedEventHandler, |page, _came| {
            if let Some(events) = page.events() {
                events.focused();
            }
            Ok(())
        });
        let leaves = told!(MoveFocusRequestedEventHandler, |page, asked| {
            let mut reason = COREWEBVIEW2_MOVE_FOCUS_REASON_NEXT;
            // SAFETY: `reason` is a stack local out-parameter.
            unsafe {
                asked.Reason(&raw mut reason)?;
                asked.SetHandled(true)?;
            }
            if let Some(events) = page.events() {
                events.left(if reason == COREWEBVIEW2_MOVE_FOCUS_REASON_PREVIOUS {
                    FocusSide::Start
                } else {
                    FocusSide::End
                });
            }
            Ok(())
        });
        let this = Rc::downgrade(self);
        // Edge knows the cursor only after the move that asked for it.
        let cursor = handler!(CursorChangedEventHandler, |web, _| {
            let page = this.upgrade();
            if page.is_some_and(|page| page.is_under_the_mouse.get())
                && let Some(web) = web
            {
                set_cursor_of(&web)?;
            }
            Ok(())
        });
        // SAFETY: calls on objects of this thread, whose handlers own what they hold; `token` is a
        // stack local, and no handler is taken away before its web view.
        unsafe {
            web.core.add_NavigationStarting(&starts, &raw mut token)?;
            // Of a frame's documents too, which are let go.
            (web.core).AddWebResourceRequestedFilter(
                w!("*"),
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT,
            )?;
            web.core.add_WebResourceRequested(&asks, &raw mut token)?;
            web.core.add_ContentLoading(&comes, &raw mut token)?;
            (web.core.cast::<ICoreWebView2_2>()?).add_DOMContentLoaded(&paints, &raw mut token)?;
            web.core.add_NavigationCompleted(&ends, &raw mut token)?;
            web.core.add_NewWindowRequested(&windows, &raw mut token)?;
            web.core.add_WebMessageReceived(&says, &raw mut token)?;
            web.core.add_ProcessFailed(&fails, &raw mut token)?;
            (web.core).add_SourceChanged(&changed!(SourceChangedEventHandler), &raw mut token)?;
            (web.core).add_HistoryChanged(&changed!(HistoryChangedEventHandler), &raw mut token)?;
            (web.core).add_DocumentTitleChanged(
                &changed!(DocumentTitleChangedEventHandler),
                &raw mut token,
            )?;
            web.controller.add_GotFocus(&focused, &raw mut token)?;
            (web.controller).add_MoveFocusRequested(&leaves, &raw mut token)?;
            web.composition.add_CursorChanged(&cursor, &raw mut token)?;
        }
        Ok(())
    }

    /// What asks whether the main frame may go. What cannot be asked about, or fails while it is,
    /// stays.
    fn starting(self: &Rc<Self>) -> ICoreWebView2NavigationStartingEventHandler {
        let this = Rc::downgrade(self);
        handler!(NavigationStartingEventHandler, |web, asked| {
            let Some(asked) = asked else { return Ok(()) };
            // SAFETY: a call on an object of this thread, with a plain value.
            unsafe { asked.SetCancel(true)? };
            if let (Some(page), Some(web)) = (this.upgrade(), web)
                && page.may_go(&web, &asked)?
            {
                // SAFETY: as above.
                unsafe { asked.SetCancel(false)? };
            }
            Ok(())
        })
    }

    /// A request of a navigation that was not to go on is answered here with nothing.
    fn keeps_back(&self, asked: &ICoreWebView2WebResourceRequestedEventArgs) -> Result<()> {
        // SAFETY: calls on objects of this thread, whose out-parameters are stack locals.
        let uri = unsafe {
            let request = asked.Request()?;
            text(|uri| request.Uri(uri))?
        };
        if !self.kept_back.borrow_mut().takes(&uri, Instant::now()) {
            return Ok(());
        }
        let Some(web) = self.web() else { return Ok(()) };
        // SAFETY: calls on objects of this thread, with constants.
        unsafe {
            let environment = web.core.cast::<ICoreWebView2_2>()?.Environment()?;
            let nothing =
                environment.CreateWebResourceResponse(None, 204, w!("No Content"), w!(""))?;
            asked.SetResponse(&nothing)
        }
    }

    fn may_go(
        &self,
        web: &ICoreWebView2,
        asked: &ICoreWebView2NavigationStartingEventArgs,
    ) -> Result<bool> {
        let mut edge = 0;
        let mut kind = COREWEBVIEW2_NAVIGATION_KIND::default();
        // SAFETY: calls on objects of this thread, whose out-parameters are stack locals.
        let (uri, is_redirect, is_pressed, is_form) = unsafe {
            asked.NavigationId(&raw mut edge)?;
            (asked.cast::<ICoreWebView2NavigationStartingEventArgs3>()?)
                .NavigationKind(&raw mut kind)?;
            let headers = asked.RequestHeaders()?;
            (
                text(|uri| asked.Uri(uri))?,
                answer(|is| asked.IsRedirected(is))?,
                answer(|is| asked.IsUserInitiated(is))?,
                // Only what is sent with a body has one.
                answer(|is| headers.Contains(w!("Content-Type"), is))?,
            )
        };
        let is_a_text = navigation::names_a_text(&uri);
        let before = self.navigations.borrow().page(edge);
        let by = match (is_redirect, before) {
            (true, Some(before)) => GoingBy::Redirect(before),
            // Of a navigation that was not to go on.
            (true, None) => return Ok(false),
            (false, _) if kind == COREWEBVIEW2_NAVIGATION_KIND_BACK_OR_FORWARD => GoingBy::History,
            (false, _) => {
                // The address that is shown already may be a reload to Edge where it was ordered.
                let ordered = (self.orders.borrow_mut()).take(&uri, is_a_text);
                ordered.unwrap_or(match (is_pressed, is_form) {
                    _ if kind == COREWEBVIEW2_NAVIGATION_KIND_RELOAD => GoingBy::Reload,
                    (true, true) => GoingBy::Form,
                    (true, false) => GoingBy::Link { pressed: true },
                    (false, _) => GoingBy::Other,
                })
            }
        };
        let to = if is_a_text {
            GoingTo::Text
        } else {
            GoingTo::Address(&uri)
        };
        let NavigationDecision::Go(page, channel) = self.end.may_go(to, by) else {
            // Edge asks for no page by itself that is sent something, or is a text.
            if !is_a_text && !is_form {
                self.kept_back.borrow_mut().keep(uri, Instant::now());
            }
            return Ok(false);
        };
        self.kept_back.borrow_mut().release(&uri);
        // SAFETY: a call on an object of this thread. A setting of this moment holds from the
        // document on that is on its way.
        unsafe { (web.Settings()?).SetIsWebMessageEnabled(channel == PageChannel::Open)? };
        self.navigations.borrow_mut().record_navigation(edge, page);
        self.is_a_download.set(false);
        self.end.began(page);
        Ok(true)
    }

    fn on_content_loading(&self, came: &ICoreWebView2ContentLoadingEventArgs) -> Result<()> {
        let mut edge = 0;
        // SAFETY: calls on an object of this thread, whose out-parameters are stack locals.
        let is_an_error = unsafe {
            came.NavigationId(&raw mut edge)?;
            answer(|is| came.IsErrorPage(is))?
        };
        self.shows_an_error.set(is_an_error);
        if is_an_error {
            self.on_painted();
            return Ok(());
        }
        let page = self.navigations.borrow_mut().commit(edge);
        if let Some(page) = page {
            self.has_shown.set(true);
            self.end.committed(page);
        }
        Ok(())
    }

    fn on_navigation_completed(
        &self,
        over: &ICoreWebView2NavigationCompletedEventArgs,
    ) -> Result<()> {
        let mut edge = 0;
        let mut status = COREWEBVIEW2_WEB_ERROR_STATUS::default();
        let mut http = 0;
        // SAFETY: calls on objects of this thread, whose out-parameters are stack locals.
        let is_success = unsafe {
            over.NavigationId(&raw mut edge)?;
            over.WebErrorStatus(&raw mut status)?;
            (over.cast::<ICoreWebView2NavigationCompletedEventArgs2>()?)
                .HttpStatusCode(&raw mut http)?;
            answer(|is| over.IsSuccess(is))?
        };
        let page = self.navigations.borrow_mut().finish(edge);
        if let Some((page, has_come)) = page {
            // A server's own page of an error is a page, as on every other engine.
            let is_there = is_success
                || has_come && http >= 400 && status == COREWEBVIEW2_WEB_ERROR_STATUS_UNKNOWN;
            let is_a_download = self.is_a_download.take();
            let end = match reason(status) {
                _ if is_there => NavigationEnd::Finished,
                Some(why) => NavigationEnd::Failed(why),
                // One that was a frame's fails with a reason of its own.
                None if is_a_download => NavigationEnd::GivenUp,
                None if status == COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED => {
                    NavigationEnd::GivenUp
                }
                None => NavigationEnd::Failed("the connection failed"),
            };
            if has_come {
                self.on_painted();
            }
            self.end.ended(page, end);
        }
        if let Some(web) = self.web() {
            self.tell_facts(&web);
            self.suspend(&web);
        }
        Ok(())
    }

    /// A window the page asked for is a navigation of the main frame. It is asked about before it
    /// takes the place of one on its way, and again as it begins.
    fn window(&self, asked: &ICoreWebView2NewWindowRequestedEventArgs) -> Result<()> {
        // SAFETY: calls on objects of this thread, whose out-parameters are stack locals.
        let (uri, pressed) = unsafe {
            asked.SetHandled(true)?;
            (
                text(|uri| asked.Uri(uri))?,
                answer(|is| asked.IsUserInitiated(is))?,
            )
        };
        let by = GoingBy::Link { pressed };
        let may_go = self.end.may_go(GoingTo::Address(&uri), by);
        let (NavigationDecision::Go(..), Ok(address), Some(web)) =
            (may_go, HttpUrl::try_new(&uri), self.web())
        else {
            return Ok(());
        };
        if !self.orders.borrow_mut().window(address, by) {
            return Ok(());
        }
        // SAFETY: a call on an object of this thread; the address lives through it.
        let ordered = unsafe { web.core.Navigate(&HSTRING::from(uri)) };
        ordered.inspect_err(|_| self.orders.borrow_mut().take_back())
    }

    fn hears(&self, said: &ICoreWebView2WebMessageReceivedEventArgs) -> Result<()> {
        // SAFETY: calls on an object of this thread, whose out-parameters are stack locals.
        let (origin, said) = unsafe {
            (
                text(|origin| said.Source(origin))?,
                // An error for what is no text, which no engine is heard by.
                text(|text| said.TryGetWebMessageAsString(text))?,
            )
        };
        self.end.heard(&origin, &said);
        Ok(())
    }

    fn fails(&self, failed: &ICoreWebView2ProcessFailedEventArgs) -> Result<()> {
        let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
        // SAFETY: `kind` is a stack local out-parameter.
        unsafe { failed.ProcessFailedKind(&raw mut kind)? };
        if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED {
            self.runtime.on_process_ended();
            self.end.lost("the browser's process ended");
        } else if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED {
            self.end.lost("the page's process ended");
        }
        // Edge starts the others again by itself.
        Ok(())
    }

    fn on_painted(&self) {
        self.is_painted.set(true);
        if let Some(events) = self.events() {
            events.ready();
        }
    }

    fn tell_facts(&self, web: &Web) {
        if let Ok(facts) = self.facts(&web.core) {
            self.end.facts(facts);
        }
    }

    fn facts(&self, web: &ICoreWebView2) -> Result<PageFacts> {
        // SAFETY: calls on an object of this thread, whose out-parameters are stack locals.
        let (source, title, back, forward) = unsafe {
            (
                text(|source| web.Source(source))?,
                text(|title| web.DocumentTitle(title))?,
                answer(|can| web.CanGoBack(can))?,
                answer(|can| web.CanGoForward(can))?,
            )
        };
        let mut facts = PageFacts::new();
        if self.has_shown.get() && !self.shows_an_error.get() {
            let address = HttpUrl::try_new(&source);
            facts.shown = EngineValue::Is(address.map_or(WebContent::Text, WebContent::Address));
            facts.title = EngineValue::Is(navigation::title(&title, &source).into());
        }
        facts.can_go_back = EngineValue::Is(back);
        facts.can_go_forward = EngineValue::Is(forward);
        Ok(facts)
    }

    fn go(&self, to: &PageTarget) {
        let Some(web) = self.web() else { return };
        self.orders.borrow_mut().target(to);
        // SAFETY: calls on an object of this thread; the texts live through them.
        let ordered = unsafe {
            match to {
                PageTarget::Address(address) => {
                    (web.core).Navigate(&HSTRING::from(address.as_str()))
                }
                PageTarget::Text(text) => web.core.NavigateToString(&HSTRING::from(&**text)),
                _ => Err(Error::empty()),
            }
        };
        let Err(error) = ordered else { return };
        self.orders.borrow_mut().take_back();
        let asked = match to {
            PageTarget::Address(address) => GoingTo::Address(address.as_str()),
            _ => GoingTo::Text,
        };
        if let NavigationDecision::Go(page, _) = self.end.may_go(asked, GoingBy::Other) {
            self.end.began(page);
            (self.end).ended(page, NavigationEnd::Failed(&error.message()));
        }
    }

    /// The web view is where the page is shown, or out of sight.
    fn sits_in(&self, web: &Web) -> Result<()> {
        let view = self.view.borrow().clone();
        let Some(view) = view else {
            return self.parks(web);
        };
        // SAFETY: calls on objects of this thread and FLUI's window, which is of it too.
        unsafe {
            web.controller.SetParentWindow(view.window)?;
            web.composition.SetRootVisualTarget(&view.visual)?;
            self.lay_out(web, &view)?;
            web.controller.SetIsVisible(true)?;
            web.core.cast::<ICoreWebView2_8>()?.SetIsMuted(false)?;
        }
        if self.is_painted.get() {
            view.events.ready();
        }
        self.waits_for_focus
            .take()
            .map_or(Ok(()), |from| focus(web, from))
    }

    fn parks(&self, web: &Web) -> Result<()> {
        self.is_under_the_mouse.set(false);
        let parking = self.runtime.parking()?;
        // SAFETY: calls on objects of this thread and a window of it.
        unsafe {
            web.controller.SetIsVisible(false)?;
            web.core.cast::<ICoreWebView2_8>()?.SetIsMuted(true)?;
            web.composition.SetRootVisualTarget(None::<&IUnknown>)?;
            web.controller.SetParentWindow(parking)?;
        }
        self.suspend(web);
        Ok(())
    }

    /// A page that rests takes no processor. Edge lets one that loads or plays go on, so this is
    /// said again as a navigation is over, which wakes it.
    fn suspend(&self, web: &Web) {
        if self.view.borrow().is_some() {
            return;
        }
        let done = handler!(TrySuspendCompletedHandler, |_, _| Ok(()));
        if let Ok(web) = web.core.cast::<ICoreWebView2_3>() {
            // SAFETY: a call on an object of this thread, and a handler that holds nothing.
            let _ = unsafe { web.TrySuspend(&done) };
        }
    }

    /// The web view draws device pixels into a visual that counts in logical ones.
    fn lay_out(&self, web: &Web, view: &View) -> Result<()> {
        let (_, scale) = self.size.get();
        let to_logical = Matrix3x2 {
            M11: (1.0 / scale) as f32,
            M22: (1.0 / scale) as f32,
            ..Matrix3x2::default()
        };
        // SAFETY: calls on objects of this thread, which read the values for the call.
        unsafe {
            (web.controller.cast::<ICoreWebView2Controller3>()?).SetRasterizationScale(scale)?;
            web.controller.SetBounds(self.bounds())?;
            view.visual.SetTransform2(&raw const to_logical)?;
            view.device.Commit()
        }
    }

    /// Where the web view is in the window, in device pixels. Its visual draws from its own corner
    /// whatever this says.
    fn bounds(&self) -> RECT {
        let ((size, scale), origin) = (self.size.get(), self.origin.get());
        let (left, top) = ((origin.x * scale).round(), (origin.y * scale).round());
        RECT {
            left: left as i32,
            top: top as i32,
            right: (left + (size.width * scale).ceil()) as i32,
            bottom: (top + (size.height * scale).ceil()) as i32,
        }
    }

    /// The mouse's messages by its older names, which a touch is told by too where nobody takes it.
    fn mouse(&self, web: &Web, message: &NativeViewMessage) -> Result<()> {
        let (_, scale) = self.size.get();
        let device = |side: f64| (side * scale) as i32;
        // One that leaves is nowhere, which Edge asks to have as zero.
        let position = (message.position)
            .filter(|_| message.number != WM_MOUSELEAVE)
            .unwrap_or_default();
        let kind = COREWEBVIEW2_MOUSE_EVENT_KIND(message.number as i32);
        let keys = COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS((message.wparam & 0xffff) as i32);
        // The turn of a wheel, signed, or which of the extra buttons it is.
        let data = i32::from((message.wparam >> 16) as u16 as i16) as u32;
        let at = POINT {
            x: device(position.x),
            y: device(position.y),
        };
        // SAFETY: a call on an object of this thread, with plain values.
        unsafe { web.composition.SendMouseInput(kind, keys, data, at) }
    }
}

/// The keyboard goes into the page.
fn focus(web: &Web, from: FocusSide) -> Result<()> {
    let reason = match from {
        FocusSide::End => COREWEBVIEW2_MOVE_FOCUS_REASON_PREVIOUS,
        FocusSide::Start => COREWEBVIEW2_MOVE_FOCUS_REASON_NEXT,
    };
    // SAFETY: a call on an object of this thread.
    unsafe { web.controller.MoveFocus(reason) }
}

/// The mouse has the cursor `web` shows where it is.
fn set_cursor_of(web: &ICoreWebView2CompositionController) -> Result<()> {
    let mut cursor = HCURSOR::default();
    // SAFETY: `cursor` is a stack local out-parameter, and the system's own cursor is set on the
    // thread of the window that has the mouse.
    unsafe {
        web.Cursor(&raw mut cursor)?;
        // It has none before the page asked for one.
        if cursor.is_invalid() {
            return Err(Error::empty());
        }
        SetCursor(Some(cursor));
    }
    Ok(())
}

/// Why a page did not come, for a developer.
fn reason(status: COREWEBVIEW2_WEB_ERROR_STATUS) -> Option<&'static str> {
    Some(match status {
        COREWEBVIEW2_WEB_ERROR_STATUS_HOST_NAME_NOT_RESOLVED => "the host has no address",
        COREWEBVIEW2_WEB_ERROR_STATUS_CANNOT_CONNECT => "the host does not answer",
        COREWEBVIEW2_WEB_ERROR_STATUS_TIMEOUT => "the host did not answer in time",
        status if (1..=5).contains(&status.0) => "the host's certificate is not to be trusted",
        _ => return None,
    })
}

impl EnginePage for EdgePage {
    fn go(&self, to: &PageTarget) {
        self.0.go(to);
    }

    fn step(&self, step: PageStep) {
        let Some(web) = self.0.web() else { return };
        // A step there is none of does nothing.
        // SAFETY: calls on an object of this thread.
        let _ = unsafe {
            match step {
                PageStep::Back => web.core.GoBack(),
                PageStep::Forward => web.core.GoForward(),
                PageStep::Reload => web.core.Reload(),
                PageStep::Stop => web.core.Stop(),
            }
        };
    }

    fn place(&self, at: Option<NativeViewMounting>) {
        type Native = (HWND, IDCompositionDevice, IDCompositionVisual);
        let view = match at {
            None => None,
            Some(mounting) => {
                let Some((window, device, visual)) = mounting.container.get::<Native>().cloned()
                else {
                    return self.0.end.lost("the window is not composed of visuals");
                };
                self.0.size.set((mounting.size, mounting.scale));
                Some(View {
                    window,
                    device,
                    visual,
                    events: mounting.events,
                })
            }
        };
        self.0.view.replace(view);
        // The place before had the keyboard, if one had.
        self.0.waits_for_focus.set(None);
        if let Some(web) = self.0.web()
            && let Err(error) = self.0.sits_in(&web)
        {
            self.0.end.lost(&error.to_string());
        }
    }

    fn resized(&self, size: Size<f64>, scale: f64) {
        self.0.size.set((size, scale));
        let view = self.0.view.borrow().clone();
        if let Some((web, view)) = self.0.web().zip(view) {
            let _ = self.0.lay_out(&web, &view);
        }
    }

    fn moved(&self, origin: Point<f64>) {
        self.0.origin.set(origin);
        if let Some(web) = self.0.web() {
            // SAFETY: calls on an object of this thread, with a plain value.
            let _ = unsafe {
                (web.controller.SetBounds(self.0.bounds()))
                    .and_then(|()| web.controller.NotifyParentWindowPositionChanged())
            };
        }
    }

    fn focus(&self, from: FocusSide) {
        match self.0.web() {
            Some(web) => {
                let _ = focus(&web, from);
            }
            None => self.0.waits_for_focus.set(Some(from)),
        }
    }

    fn unfocus(&self) {
        self.0.waits_for_focus.set(None);
    }

    fn message(&self, message: &NativeViewMessage) -> Option<isize> {
        let web = self.0.web()?;
        match message.number {
            WM_SETCURSOR => {
                set_cursor_of(&web.composition).ok()?;
                Some(1)
            }
            WM_MOUSELEAVE | WM_MOUSEFIRST..=WM_MOUSELAST => {
                (self.0.is_under_the_mouse).set(message.number != WM_MOUSELEAVE);
                self.0.mouse(&web, message).ok()?;
                Some(0)
            }
            _ => None,
        }
    }
}

impl Drop for EdgePage {
    fn drop(&mut self) {
        // Edge may report something in the middle of it, which nobody waits for.
        let web = self.0.web.take();
        if let Some(web) = web {
            // SAFETY: a call on an object of this thread, let go of here.
            let _ = unsafe { web.controller.Close() };
        }
    }
}
