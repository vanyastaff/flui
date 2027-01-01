//! [`WebPage`] and [`WebView`]: a web page the application holds, and the widget that shows it
//! (ADR-0597).

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;

use flui_foundation::{CreationSite, Subscription, ValueKey};
use flui_interaction::focus::FocusNode;
use flui_platform::http::HttpUrl;
use flui_platform::launch::LauncherCapability;
use flui_platform::native_view::NativeViewEvent;
use flui_platform::web_page::{
    HeldPage, Loading, PageEngine, PageMessage, PageShowing, PageState, PageStep, PageTarget,
    Refusals, TextTooLong, WebContent, WebPageCapability, WebPageRules,
};
use flui_platform::{EngineValue, Unsupported};
use flui_view::UnmountHook;
use flui_view::handler::value_callback;
use flui_view::prelude::*;

use crate::NativeView;

/// A web page the application holds. A [`WebView`] shows it, and the page outlives the widget: one
/// taken off the screen for another tab keeps its text, its place and its history where the engine
/// can keep them.
///
/// It is made in `create_state` and kept in the state. Its facts are signals of that state: they are
/// read in `build`, in the window the state is of, for as long as the state lives. Another state
/// reads the same page by [`shared_with`](Self::shared_with); a [`WebView`] shows it in any window
/// as it is. A fact the engine never tells is [`EngineValue::Never`]. Clones are the same page.
///
/// ```
/// use flui_platform::http::HttpUrl;
/// use flui_platform::EngineValue;
/// use flui_platform::web_page::WebPageRules;
/// use flui_widgets::prelude::*;
/// use flui_widgets::{WebPage, WebView};
///
/// #[derive(Clone, StatefulView)]
/// struct Help(HttpUrl);
///
/// struct HelpState(WebPage);
///
/// impl StatefulView for Help {
///     type State = HelpState;
///
///     fn create_state(&self, ctx: &dyn LifecycleContext) -> HelpState {
///         HelpState(WebPage::open(ctx, self.0.clone(), WebPageRules::new()))
///     }
/// }
///
/// impl ViewState<Help> for HelpState {
///     fn build(&self, _: &Help, ctx: &dyn BuildContext) -> impl IntoView {
///         let title = match self.0.title().get(ctx) {
///             EngineValue::Is(title) => title.to_string(),
///             _ => "Help".to_owned(),
///         };
///         Column::new((
///             Text::new(title),
///             Expanded::new(WebView::new(&self.0).placeholder(Text::new("Loading"))),
///         ))
///     }
/// }
/// ```
///
/// # What it may do
///
/// Nothing the application does not name in its [`WebPageRules`]. It stays in the origins of the
/// addresses the application asked for; a link the user presses to another one opens in the
/// user's browser. It says nothing to the application unless its origin is
/// [heard](WebPageRules::hears), and then to [`on_message`](Self::on_message).
/// In a browser nobody asks FLUI where a page goes, so a page is shown there under
/// [`WebPageRules::anywhere`] alone, and is [`PageEngine::Unguarded`] without it.
///
/// A sign-in does not belong here: a user cannot tell the application's page from the service's,
/// and services refuse such pages (RFC 8252 §8.12). Open it by the launcher.
#[derive(Clone)]
pub struct WebPage(Rc<Page>);

struct Page {
    /// Or why there is none, as where no engine is registered.
    held: Result<HeldPage, Unsupported>,
    told: Facts,
    writer: WriterSource,
    _following: Option<Subscription>,
    hearing: Rc<Hearing>,
    /// Ends the hearing with the state, whose callback may hold the page that holds it.
    _unmount: UnmountHook,
}

/// Who is told what the page says, for as long as the state is mounted.
#[derive(Default)]
struct Hearing {
    following: RefCell<Option<Subscription>>,
    /// Which callback it is: one that another replaced is told nothing more, not even the messages
    /// that wait while it runs.
    serial: Cell<u64>,
    is_over: Cell<bool>,
}

impl Hearing {
    fn ends_with(self: &Rc<Self>, ctx: &dyn LifecycleContext) -> UnmountHook {
        let hearing = Rc::clone(self);
        ctx.on_unmount(Box::new(move || {
            hearing.is_over.set(true);
            hearing.replace(|_| None);
        }))
    }

    /// Lets go of the callback before and takes what `next` makes of the number it is given.
    fn replace(&self, next: impl FnOnce(u64) -> Option<Subscription>) {
        let serial = self.serial.get() + 1;
        self.serial.set(serial);
        let before = self.following.replace(next(serial));
        // A callback's captures are the application's: they go with nothing borrowed.
        drop(before);
    }
}

/// What a page is, a signal for each fact, so that a title that changes builds the bar and not the
/// page around it.
#[derive(Clone, Copy)]
struct Facts {
    shown: Signal<EngineValue<WebContent>>,
    title: Signal<EngineValue<Rc<str>>>,
    can_go_back: Signal<EngineValue<bool>>,
    can_go_forward: Signal<EngineValue<bool>>,
    loading: Signal<Loading>,
    engine: Signal<PageEngine>,
    refusals: Signal<Refusals>,
    dropped: Signal<u64>,
}

impl Facts {
    fn new(ctx: &dyn LifecycleContext, state: PageState) -> Self {
        Self {
            shown: ctx.signal(state.facts.shown),
            title: ctx.signal(state.facts.title),
            can_go_back: ctx.signal(state.facts.can_go_back),
            can_go_forward: ctx.signal(state.facts.can_go_forward),
            loading: ctx.signal(state.loading),
            engine: ctx.signal(state.engine),
            refusals: ctx.signal(state.refusals),
            dropped: ctx.signal(state.dropped),
        }
    }

    /// The signals are those of `state`. One whose widget is off the tree takes nothing.
    fn follow(self, ctx: &EventContext<'_>, state: PageState) {
        let _ = self.shown.set_if_changed(ctx, state.facts.shown);
        let _ = self.title.set_if_changed(ctx, state.facts.title);
        let _ = (self.can_go_back).set_if_changed(ctx, state.facts.can_go_back);
        let _ = (self.can_go_forward).set_if_changed(ctx, state.facts.can_go_forward);
        let _ = self.loading.set_if_changed(ctx, state.loading);
        let _ = self.engine.set_if_changed(ctx, state.engine);
        let _ = self.refusals.set_if_changed(ctx, state.refusals);
        let _ = self.dropped.set_if_changed(ctx, state.dropped);
    }
}

impl WebPage {
    /// The page at `address` under `rules`, for the state that `ctx` creates. Nothing is loaded
    /// before the page is first shown.
    #[must_use]
    pub fn open(ctx: &dyn LifecycleContext, address: HttpUrl, rules: WebPageRules) -> Self {
        let opened = Self::of(ctx, PageTarget::Address(address), rules);
        opened.expect("BUG: an address is no text that could be too long")
    }

    /// The page whose HTML is `text`, which has an origin of nobody's and is never heard.
    ///
    /// # Errors
    /// [`TextTooLong`] past [`HeldPage::MAX_TEXT_LEN`].
    pub fn of_text(
        ctx: &dyn LifecycleContext,
        text: impl Into<Rc<str>>,
        rules: WebPageRules,
    ) -> Result<Self, TextTooLong> {
        Self::of(ctx, PageTarget::Text(text.into()), rules)
    }

    fn of(
        ctx: &dyn LifecycleContext,
        target: PageTarget,
        rules: WebPageRules,
    ) -> Result<Self, TextTooLong> {
        let pages = match ctx.capability::<WebPageCapability>() {
            Ok(pages) => pages,
            Err(why) => return Ok(Self::absent(ctx, why)),
        };
        let browser = ctx.capability::<LauncherCapability>().ok();
        Ok(Self::held(ctx, pages.open(target, rules, browser)?))
    }

    fn held(ctx: &dyn LifecycleContext, held: HeldPage) -> Self {
        let (writer, told) = (ctx.writer_source(), Facts::new(ctx, held.state()));
        let followed = writer.clone();
        let following = held.follow(move |page| {
            followed.write(|ctx| told.follow(ctx, page.state()));
        });
        let hearing = Rc::<Hearing>::default();
        Self(Rc::new(Page {
            held: Ok(held),
            told,
            writer,
            _following: Some(following),
            _unmount: hearing.ends_with(ctx),
            hearing,
        }))
    }

    fn absent(ctx: &dyn LifecycleContext, why: Unsupported) -> Self {
        let mut state = PageState::default();
        state.engine = PageEngine::Refused(why);
        let hearing = Rc::<Hearing>::default();
        Self(Rc::new(Page {
            held: Err(why),
            told: Facts::new(ctx, state),
            writer: ctx.writer_source(),
            _following: None,
            _unmount: hearing.ends_with(ctx),
            hearing,
        }))
    }

    /// The same page with facts of their own for the state that `ctx` creates: one in another
    /// window, or one that outlives the state the page was opened in.
    #[must_use]
    pub fn shared_with(&self, ctx: &dyn LifecycleContext) -> Self {
        match &self.0.held {
            Ok(held) => Self::held(ctx, held.clone()),
            Err(why) => Self::absent(ctx, *why),
        }
    }

    /// Calls `callback` with each message of the page, in the order they came, at a turn of the
    /// owner, for as long as the state is mounted that this was opened in or
    /// [shared with](Self::shared_with): the callback may hold the page. What came before there was
    /// one is kept for it, up to [`PageMessage::MAX_WAITING`].
    ///
    /// A page has one: another one takes its place, and each message goes to one alone where the
    /// page is [shared](Self::shared_with).
    #[must_use = "the page is what the application holds"]
    #[track_caller]
    pub fn on_message<F, R>(self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, PageMessage) -> R + 'static,
        R: EventOutcome,
    {
        let (callback, writer) = (value_callback(callback), self.0.writer.clone());
        let hearing = &self.0.hearing;
        let Some(held) = (self.0.held.as_ref().ok()).filter(|_| !hearing.is_over.get()) else {
            return self;
        };
        let of = Rc::downgrade(hearing);
        hearing.replace(|serial| {
            let is_heard = move || of.upgrade().is_some_and(|of| of.serial.get() == serial);
            // A callback that panics leaves the rest for the turn that each message taken owes.
            Some(held.follow(move |page| {
                while is_heard()
                    && let Some(message) = page.take_message()
                {
                    writer.write(|ctx| callback(ctx, message));
                }
            }))
        });
        self
    }

    /// What the page shows, not what it was asked for.
    #[must_use]
    pub fn shown(&self) -> Signal<EngineValue<WebContent>> {
        self.0.told.shown
    }

    /// Its title.
    #[must_use]
    pub fn title(&self) -> Signal<EngineValue<Rc<str>>> {
        self.0.told.title
    }

    /// Whether [`go_back`](Self::go_back) leads somewhere.
    #[must_use]
    pub fn can_go_back(&self) -> Signal<EngineValue<bool>> {
        self.0.told.can_go_back
    }

    /// Whether [`go_forward`](Self::go_forward) leads somewhere.
    #[must_use]
    pub fn can_go_forward(&self) -> Signal<EngineValue<bool>> {
        self.0.told.can_go_forward
    }

    /// What becomes of the page that is on its way.
    #[must_use]
    pub fn loading(&self) -> Signal<Loading> {
        self.0.told.loading
    }

    /// Whether an engine has the page, and why not.
    #[must_use]
    pub fn engine(&self) -> Signal<PageEngine> {
        self.0.told.engine
    }

    /// Where the page tried to go and did not.
    #[must_use]
    pub fn refusals(&self) -> Signal<Refusals> {
        self.0.told.refusals
    }

    /// How many messages were dropped: longer than [`PageMessage::MAX_LEN`], or past
    /// [`PageMessage::MAX_WAITING`].
    #[must_use]
    pub fn dropped(&self) -> Signal<u64> {
        self.0.told.dropped
    }

    /// Goes to `address`, whose origin is the page's from now on.
    pub fn load(&self, address: HttpUrl) {
        let shown = self.show(PageTarget::Address(address));
        debug_assert!(shown.is_ok(), "BUG: an address is no text that is too long");
    }

    /// Shows the HTML `text`. On macOS and iOS it is not in the history of the page:
    /// [`go_back`](Self::go_back) from the next address leads past it.
    ///
    /// # Errors
    /// [`TextTooLong`] past [`HeldPage::MAX_TEXT_LEN`], and the page is as it was.
    pub fn show_text(&self, text: impl Into<Rc<str>>) -> Result<(), TextTooLong> {
        self.show(PageTarget::Text(text.into()))
    }

    fn show(&self, target: PageTarget) -> Result<(), TextTooLong> {
        self.0
            .held
            .as_ref()
            .map_or(Ok(()), |held| held.show(target))
    }

    /// Goes back in the history of the page.
    pub fn go_back(&self) {
        self.step(PageStep::Back);
    }

    /// Goes forward in the history of the page.
    pub fn go_forward(&self) {
        self.step(PageStep::Forward);
    }

    /// Loads the page anew. A page that did not come, or whose engine was lost, is asked for
    /// again.
    pub fn reload(&self) {
        self.step(PageStep::Reload);
    }

    /// Gives up what is on its way.
    pub fn stop(&self) {
        self.step(PageStep::Stop);
    }

    fn step(&self, step: PageStep) {
        if let Ok(held) = &self.0.held {
            held.step(step);
        }
    }
}

/// Two are equal where one is a clone of the other. The same page [shared](WebPage::shared_with)
/// with another state is not: its facts are other signals.
impl PartialEq for WebPage {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl fmt::Debug for WebPage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebPage").finish_non_exhaustive()
    }
}

/// Shows a [`WebPage`] in the interface.
///
/// It is a [`NativeView`]: it takes all the room it is given, and menus, shadows and dialogs lie
/// over it. A page is shown in one place. Of several widgets with the same page the one mounted
/// last shows it, and another one its [`placeholder`](Self::placeholder), until that one goes or its
/// window turns out to have no native views.
///
/// The placeholder is there too until the page has something to show, and where there is no page:
/// [`WebPage::engine`] says why.
#[derive(Clone, StatefulView)]
pub struct WebView {
    page: WebPage,
    placeholder: Child,
    semantic_label: Rc<str>,
    focus_node: Option<Rc<FocusNode>>,
    #[view(site)]
    site: CreationSite,
}

impl WebView {
    /// Shows `page`.
    #[must_use]
    #[track_caller]
    pub fn new(page: &WebPage) -> Self {
        Self {
            page: page.clone(),
            placeholder: Child::empty(),
            semantic_label: "".into(),
            focus_node: None,
            site: CreationSite::here(),
        }
    }

    /// What a screen reader calls the page. In a browser it has no other name: the title of a page
    /// from elsewhere is not told there.
    #[must_use]
    pub fn semantic_label(mut self, label: impl Into<Rc<str>>) -> Self {
        self.semantic_label = label.into();
        self
    }

    /// What is seen in the page's place while it cannot be: nothing without this.
    #[must_use]
    pub fn placeholder(mut self, placeholder: impl IntoView) -> Self {
        self.placeholder = Child::some(placeholder.into_view());
        self
    }

    /// The page's place in the focus around it ([`NativeView::focus_node`]).
    #[must_use]
    pub fn focus_node(mut self, node: Rc<FocusNode>) -> Self {
        self.focus_node = Some(node);
        self
    }
}

impl fmt::Debug for WebView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebView").finish_non_exhaustive()
    }
}

/// The state of a [`WebView`]: its turn to show the page.
#[derive(Debug)]
pub struct WebViewState {
    turn: Option<Turn>,
    /// How many pages it had before this one.
    pages: u64,
    /// The page and the place of [`PageState::places`] this widget was built for.
    built_for: Signal<(u64, u64)>,
    writer: WriterSource,
}

/// A widget's turn to show a page, by signals of the widget's own window.
struct Turn {
    showing: Rc<PageShowing>,
    _following: Subscription,
}

impl fmt::Debug for Turn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Turn").field(&self.showing).finish()
    }
}

impl WebViewState {
    /// Begins to show the page of `view`, the last one that did.
    fn begin(&mut self, view: &WebView) {
        self.turn = view.page.0.held.as_ref().ok().map(|held| {
            let showing = Rc::new(held.showing());
            showing.label(&view.semantic_label);
            let (writer, built_for, page) = (self.writer.clone(), self.built_for, self.pages);
            let following = held.follow(move |held| {
                let place = (page, held.state().places);
                // A widget that is off the tree by now takes nothing.
                writer.write(|ctx| {
                    let _ = built_for.set_if_changed(ctx, place);
                });
            });
            Turn {
                showing,
                _following: following,
            }
        });
    }
}

impl StatefulView for WebView {
    type State = WebViewState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> WebViewState {
        let mut state = WebViewState {
            turn: None,
            pages: 0,
            built_for: ctx.signal((0, 0)),
            writer: ctx.writer_source(),
        };
        state.begin(self);
        state
    }
}

impl ViewState<WebView> for WebViewState {
    fn build(&self, view: &WebView, ctx: &dyn BuildContext) -> impl IntoView {
        // Who shows the page changes with this alone.
        let _ = self.built_for.get(ctx);
        let showing = self.turn.as_ref().map(|turn| &turn.showing);
        let shown = showing.and_then(|showing| Some((showing, showing.view()?)));
        // Where there is nothing to mount, the widget is laid out as one that waits.
        let (number, mut place) = match shown {
            None => (None, NativeView::of(None)),
            Some((showing, (number, source))) => {
                let showing = Rc::downgrade(showing);
                let place = NativeView::new(source).on_event(move |_ctx, event| {
                    if let (NativeViewEvent::Gone(why), Some(showing)) = (event, showing.upgrade())
                    {
                        showing.went(number, &why);
                    }
                });
                (Some(number), place)
            }
        };
        if let Some(placeholder) = view.placeholder.as_ref() {
            place = place.placeholder(placeholder.clone());
        }
        PagePlace {
            key: ValueKey::new((self.pages, number)),
            place: match &view.focus_node {
                Some(node) => place.focus_node(Rc::clone(node)),
                None => place,
            },
        }
    }

    fn did_update_view(&mut self, old_view: &WebView, new_view: &WebView) {
        if old_view.page.0.held != new_view.page.0.held {
            self.pages += 1;
            self.begin(new_view);
        } else if let Some(turn) = &self.turn {
            turn.showing.label(&new_view.semantic_label);
        }
    }
}

/// One native view of a page: another one is another widget, as a view is mounted once.
#[derive(Clone, StatelessView)]
struct PagePlace {
    #[view(key)]
    key: ValueKey<(u64, Option<u64>)>,
    place: NativeView,
}

impl StatelessView for PagePlace {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.place.clone()
    }
}
