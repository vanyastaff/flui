//! `WebPage` and `WebView` (ADR-0597): a page outlives the widget that shows it, and goes to the
//! one that shows it last. What a page may do and how it lives is tested below them, in
//! `flui-platform`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::geometry::Size;
use flui_foundation::{ChangeNotifier, Listenable, TextDirection};
use flui_interaction::focus::FocusNode;
use flui_platform::capability::{CapabilityRegistrar, Plugin, ProviderContext};
use flui_platform::http::HttpUrl;
use flui_platform::native_view::FocusSide;
use flui_platform::testing::{PageCall, ScriptedEngine};
use flui_platform::web_page::{
    GoingBy, Loading, PageEngine, PageStep, PageTarget, WebPageCapability, WebPageRules, WebPages,
};
use flui_platform::{EngineValue, Unsupported, UnsupportedReason};
use flui_testing::host::{HeadlessHost, HeadlessWindow};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};
use flui_widgets::prelude::*;
use flui_widgets::{AnimatedBuilder, WebPage, WebView};

const HELP: &str = "https://flui.rs/help";
const GUIDE: &str = "https://flui.rs/guide";
const OTHER: &str = "https://other.example/";

fn url(address: &str) -> HttpUrl {
    HttpUrl::try_new(address).expect("a web address")
}

fn provider(
    engine: &ScriptedEngine,
) -> impl Fn(&ProviderContext<'_>) -> Result<WebPages, Unsupported> + 'static {
    let engine = engine.clone();
    move |ctx| Ok(WebPages::new(engine.clone(), ctx.completions().clone()))
}

type Build = Rc<dyn Fn(&[WebPage; 2]) -> BoxedView>;

/// Holds two pages and shows the facts of the first and what `build` makes of them.
#[derive(Clone, StatefulView)]
struct Holder {
    rules: WebPageRules,
    build: Build,
    kept: Rc<RefCell<Option<WebPage>>>,
    told: Rc<Facts>,
}

/// What the widgets of the first page's facts read.
#[derive(Default)]
struct Facts {
    /// How many times the widget of the title was built.
    titles: Cell<usize>,
    life: RefCell<(Loading, PageEngine)>,
}

struct HolderState([WebPage; 2]);

impl StatefulView for Holder {
    type State = HolderState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> HolderState {
        let pages = [HELP, OTHER].map(|at| WebPage::open(ctx, url(at), self.rules.clone()));
        self.kept.replace(Some(pages[0].clone()));
        HolderState(pages)
    }
}

impl ViewState<Holder> for HolderState {
    fn build(&self, view: &Holder, _ctx: &dyn BuildContext) -> impl IntoView {
        let first = &self.0[0];
        Column::new((
            Title(first.clone(), Rc::clone(&view.told)),
            Life(first.clone(), Rc::clone(&view.told)),
            Expanded::new((view.build)(&self.0)),
        ))
    }
}

#[derive(Clone, StatelessView)]
struct Title(WebPage, Rc<Facts>);

impl StatelessView for Title {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        self.1.titles.set(self.1.titles.get() + 1);
        Text::new(match self.0.title().get(ctx) {
            EngineValue::Is(title) => format!("Title: {title}"),
            EngineValue::NotYet => "Title: none yet".to_owned(),
            EngineValue::Never => "Title: never".to_owned(),
        })
    }
}

#[derive(Clone, StatelessView)]
struct Life(WebPage, Rc<Facts>);

impl StatelessView for Life {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let life = (self.0.loading().get(ctx), self.0.engine().get(ctx));
        self.1.life.replace(life);
        SizedBox::shrink()
    }
}

struct Scene {
    t: Tester,
    engine: ScriptedEngine,
    page: WebPage,
    changed: Rc<ChangeNotifier>,
    told: Rc<Facts>,
}

impl Scene {
    fn open(engine: ScriptedEngine, build: impl Fn(&[WebPage; 2]) -> BoxedView + 'static) -> Self {
        let window = TestWindow::new(WindowSpec::new(200, 100)).native_views();
        Self::over(engine, window, build)
    }

    fn over(
        engine: ScriptedEngine,
        window: TestWindow,
        build: impl Fn(&[WebPage; 2]) -> BoxedView + 'static,
    ) -> Self {
        let window = window.capability::<WebPageCapability>(provider(&engine));
        let mut scene = Self::open_in(window, build);
        scene.engine = engine;
        scene
    }

    fn open_in(window: TestWindow, build: impl Fn(&[WebPage; 2]) -> BoxedView + 'static) -> Self {
        let changed = Rc::new(ChangeNotifier::new());
        let holder = Holder {
            rules: WebPageRules::new().hears(&url(HELP)),
            build: Rc::new(build),
            kept: Rc::default(),
            told: Rc::default(),
        };
        let (kept, told) = (Rc::clone(&holder.kept), Rc::clone(&holder.told));
        let rebuilt = Rc::clone(&changed) as Rc<dyn Listenable>;
        let app = move || {
            let holder = holder.clone();
            // Another builder each time, so that the page around the web view is built again.
            let build = Rc::clone(&holder.build);
            Holder {
                build: Rc::new(move |pages| build(pages)),
                ..holder
            }
        };
        let app = Directionality::new(TextDirection::Ltr, AnimatedBuilder::new(rebuilt, app));
        let mut t = Tester::mount_in(app, window);
        t.pump();
        let page = kept.borrow().clone().expect("the page is made");
        let mut scene = Self {
            t,
            engine: ScriptedEngine::new(),
            page,
            changed,
            told,
        };
        scene.settle();
        scene
    }

    fn settle(&mut self) {
        for _ in 0..6 {
            self.t.pump();
        }
    }

    fn rebuild(&mut self) {
        self.changed.notify_listeners();
        self.settle();
    }

    fn loading(&self) -> Loading {
        self.told.life.borrow().0.clone()
    }

    fn made_by(&self) -> PageEngine {
        self.told.life.borrow().1.clone()
    }

    fn texts(&mut self, text: &str) -> usize {
        self.t.find_all(&find::text(text).all()).len()
    }

    /// The size of the native views the window shows now.
    fn views(&mut self) -> Vec<Size> {
        let places = self.t.platform().native_views();
        places.into_iter().map(|place| place.size).collect()
    }
}

fn shown(page: &WebPage) -> BoxedView {
    WebView::new(page).placeholder(Text::new("Loading")).boxed()
}

fn first([page, _]: &[WebPage; 2]) -> BoxedView {
    shown(page)
}

/// The page stands where the widget does, and each fact of it builds what reads that alone.
///
/// Red-check: write the title on each change, and its widget is built for a page with the same one.
/// ```diff
/// src/web_page.rs
/// -        let _ = self.title.set_if_changed(ctx, state.facts.title);
/// +        let _ = self.title.set(ctx, state.facts.title);
/// ```
#[test]
fn a_page_is_shown_and_its_facts_build_what_reads_them() {
    let mut scene = Scene::open(ScriptedEngine::new(), first);
    assert_eq!(scene.views().len(), 1);
    assert_eq!(scene.texts("Title: /help"), 1);

    let built = scene.told.titles.get();
    let page = scene.engine.page();
    let _ = page.begin_navigation(GUIDE, GoingBy::Other);
    scene.settle();
    assert_eq!(scene.loading(), Loading::Started);
    assert_eq!(scene.told.titles.get(), built, "its title is as it was");

    scene.page.load(url(GUIDE));
    scene.settle();
    assert_eq!(scene.texts("Title: /guide"), 1);
    scene.page.go_back();
    scene.settle();
    assert_eq!(scene.texts("Title: /help"), 1);
}

/// A page whose widget goes is kept, and shown again as it was.
#[test]
fn a_page_outlives_the_widget_that_shows_it() {
    let is_there = Rc::new(Cell::new(true));
    let there = Rc::clone(&is_there);
    let mut scene = Scene::open(ScriptedEngine::new(), move |[page, _]| {
        if there.get() {
            shown(page)
        } else {
            Text::new("Another tab").boxed()
        }
    });
    scene.page.load(url(GUIDE));
    scene.settle();
    let engine = scene.engine.page();
    let _ = engine.take_calls();

    is_there.set(false);
    scene.rebuild();
    assert_eq!(engine.take_calls(), [PageCall::Rested]);
    assert_eq!(scene.texts("Title: /guide"), 1);

    is_there.set(true);
    scene.rebuild();
    assert_eq!(engine.take_calls(), [PageCall::Placed], "nothing is loaded");
    assert_eq!(scene.views().len(), 1);
}

/// Of two widgets of one page the one mounted last has it, and the other its placeholder, until
/// that one goes.
///
/// Red-check: the first widget is not told, and keeps a hole over nothing.
/// ```diff
/// src/web_page.rs
/// -        let _ = self.built_for.get(ctx);
/// ```
#[test]
fn the_widget_mounted_last_has_the_page() {
    let is_open = Rc::new(Cell::new(false));
    let opened = Rc::new(ChangeNotifier::new());
    let (open, opens) = (Rc::clone(&is_open), Rc::clone(&opened));
    // The sheet is built apart: nothing but its own turn builds the first widget again.
    let mut scene = Scene::open(ScriptedEngine::new(), move |[page, _]| {
        let (open, of_sheet) = (Rc::clone(&open), page.clone());
        let sheet = AnimatedBuilder::new(Rc::clone(&opens) as Rc<dyn Listenable>, move || {
            if open.get() {
                let sheet = WebView::new(&of_sheet).placeholder(Text::new("Opening"));
                SizedBox::new(100.0, 20.0).child(sheet)
            } else {
                SizedBox::shrink()
            }
        });
        Row::new((Expanded::new(shown(page)), sheet)).boxed()
    });
    assert_eq!((scene.texts("Loading"), scene.views()[0].width), (0, 200.0));

    is_open.set(true);
    opened.notify_listeners();
    scene.settle();
    assert_eq!(scene.views().len(), 1);
    assert_eq!((scene.texts("Loading"), scene.texts("Opening")), (1, 0));
    assert_eq!(scene.engine.pages().len(), 1);

    is_open.set(false);
    opened.notify_listeners();
    scene.settle();
    assert_eq!((scene.texts("Loading"), scene.views()[0].width), (0, 200.0));
}

/// A page whose engine died shows its placeholder until the application asks for it.
#[test]
fn a_lost_page_comes_back_as_the_application_reloads_it() {
    let mut scene = Scene::open(ScriptedEngine::new(), first);
    scene.engine.page().end().lost("the process ended");
    scene.settle();
    assert_eq!((scene.texts("Loading"), scene.views().len()), (1, 0));
    let engine = scene.made_by();
    assert_eq!(engine, PageEngine::Lost("the process ended".into()));

    scene.page.reload();
    scene.settle();
    assert_eq!((scene.texts("Loading"), scene.views().len()), (0, 1));
    assert_eq!(scene.engine.pages().len(), 2);
}

/// Where nothing makes web pages the widget is its placeholder, and the page says why.
#[test]
fn without_an_engine_a_page_says_why() {
    let missing = TestWindow::new(WindowSpec::new(200, 100)).native_views();
    let mut scene = Scene::open_in(missing, first);
    assert_eq!(scene.texts("Loading"), 1);
    let why = match scene.made_by() {
        PageEngine::Refused(why) => why.reason,
        other => panic!("{other:?}"),
    };
    assert_eq!(why, UnsupportedReason::NotRegistered);
    scene.page.load(url(GUIDE));
    scene.settle();

    let why = Unsupported::new(UnsupportedReason::NotOnThisDevice);
    let mut scene = Scene::open(ScriptedEngine::new().refusing(why), first);
    assert_eq!((scene.texts("Loading"), scene.views().len()), (1, 0));
    assert_eq!(scene.made_by(), PageEngine::Refused(why));
}

/// A window that shows no view of the system's says it to the widget, and the widget to the page.
///
/// Red-check: leave out what the `NativeView` says, and the page is `None` for good.
/// ```diff
/// src/web_page.rs
/// -                        showing.went(number, &why);
/// +                        let _ = (showing, why);
/// ```
#[test]
fn in_a_window_without_native_views_a_page_says_why() {
    let window = TestWindow::new(WindowSpec::new(200, 100));
    let mut scene = Scene::over(ScriptedEngine::new(), window, first);
    assert_eq!((scene.texts("Loading"), scene.views().len()), (1, 0));
    assert!(matches!(scene.made_by(), PageEngine::Refused(_)));
    assert_eq!(scene.engine.pages().len(), 0, "no engine is asked");
}

/// Red-check: lose what comes while the callback runs.
/// ```diff
/// src/web_page.rs
/// -                    && let Some(message) = page.take_message()
/// +                    && let Some(message) = page.take_message().filter(|said| &*said.text != "two")
/// ```
#[test]
fn each_message_reaches_the_application_once_and_in_order() {
    let mut scene = Scene::open(ScriptedEngine::new(), first);
    let engine = scene.engine.page();
    engine.post_message(HELP, "one");
    engine.post_message(OTHER, "not heard");
    scene.settle();
    let said = Rc::new(RefCell::new(Vec::new()));
    let (hears, answers) = (Rc::clone(&said), engine.clone());
    let page = scene.page.clone().on_message(move |_ctx, message| {
        // A page that is asked and answers at once.
        if &*message.text == "one" {
            answers.post_message(HELP, "two");
        }
        hears.borrow_mut().push(message);
    });
    scene.settle();
    engine.post_message(HELP, "three");
    scene.settle();
    let texts: Vec<_> = (said.take().into_iter())
        .map(|message| (message.origin, message.text))
        .collect();
    let by_the_page = |text: &str| ("https://flui.rs".into(), text.into());
    assert_eq!(texts, ["one", "two", "three"].map(by_the_page));

    // Another callback has the place of the first.
    let last = Rc::new(Cell::new(0));
    let hears = Rc::clone(&last);
    let _page = page.on_message(move |_ctx, _| hears.set(hears.get() + 1));
    engine.post_message(HELP, "four");
    scene.settle();
    assert_eq!((said.borrow().len(), last.get()), (0, 1));
}

/// Red-check: go on with the callback that was there as the messages came.
/// ```diff
/// src/web_page.rs
/// -                while is_heard()
/// +                while true
/// ```
#[test]
fn a_callback_that_another_one_replaced_hears_nothing_more() {
    let mut scene = Scene::open(ScriptedEngine::new(), first);
    let engine = scene.engine.page();
    engine.post_message(HELP, "one");
    engine.post_message(HELP, "two");
    scene.settle();
    let said = Rc::new(RefCell::new(Vec::new()));
    let (page, hears) = (scene.page.clone(), Rc::clone(&said));
    let _page = scene.page.clone().on_message(move |_ctx, message| {
        hears.borrow_mut().push(("first", message.text));
        let hears = Rc::clone(&hears);
        let _page = (page.clone())
            .on_message(move |_ctx, message| hears.borrow_mut().push(("second", message.text)));
    });
    scene.settle();
    let texts = [("first", "one".into()), ("second", "two".into())];
    assert_eq!(said.take(), texts);
}

/// Red-check: keep the callback as the state goes, and the page in it with its engine's.
/// ```diff
/// src/web_page.rs
/// -            hearing.replace(|_| None);
/// ```
#[test]
fn a_page_its_own_callback_holds_goes_with_the_state() {
    let scene = Scene::open(ScriptedEngine::new(), first);
    let engine = scene.engine.page();
    let Scene { t, page, .. } = scene;
    let answers = page.clone();
    let _ = page.on_message(move |_ctx, _| answers.reload());
    let _ = engine.take_calls();
    drop(t);
    assert!(engine.take_calls().contains(&PageCall::Dropped));
}

/// Red-check: give the label to the page as its widget is made alone.
/// ```diff
/// src/web_page.rs
/// -            turn.showing.label(&new_view.semantic_label);
/// +            let _ = turn;
/// ```
#[test]
fn a_page_is_called_what_its_widget_calls_it() {
    let label = Rc::new(Cell::new("Help"));
    let called = Rc::clone(&label);
    let mut scene = Scene::open(ScriptedEngine::new(), move |[page, _]| {
        WebView::new(page).semantic_label(called.get()).boxed()
    });
    let engine = scene.engine.page();
    let is_called = |label: &str| {
        let calls = engine.take_calls();
        calls.contains(&PageCall::Labelled(label.to_owned()))
    };
    assert!(is_called("Help"));
    label.set("Guide");
    scene.rebuild();
    assert!(is_called("Guide"));
}

/// Opens a page in the state of one window, for whoever wants it.
#[derive(Clone, StatefulView)]
struct Opens(Rc<RefCell<Option<WebPage>>>);

impl StatefulView for Opens {
    type State = ();

    fn create_state(&self, ctx: &dyn LifecycleContext) {
        let page = WebPage::open(ctx, url(HELP), WebPageRules::new());
        self.0.replace(Some(page));
    }
}

impl ViewState<Opens> for () {
    fn build(&self, _: &Opens, _: &dyn BuildContext) -> impl IntoView {
        SizedBox::shrink()
    }
}

/// Shows a page that another window's state opened, and reads its title.
#[derive(Clone, StatefulView)]
struct ShowsWhatIsThere {
    page: WebPage,
    titles: Rc<RefCell<Vec<EngineValue<Rc<str>>>>>,
}

impl StatefulView for ShowsWhatIsThere {
    type State = WebPage;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> WebPage {
        self.page.shared_with(ctx)
    }
}

impl ViewState<ShowsWhatIsThere> for WebPage {
    fn build(&self, view: &ShowsWhatIsThere, ctx: &dyn BuildContext) -> impl IntoView {
        view.titles.borrow_mut().push(self.title().get(ctx));
        // The page as the first window has it: a widget has signals of its own.
        SizedBox::new(200.0, 100.0).child(WebView::new(&view.page))
    }
}

struct Pages(ScriptedEngine);

impl Plugin for Pages {
    fn register(&self, registrar: &mut CapabilityRegistrar) {
        registrar.provide::<WebPageCapability>(provider(&self.0));
    }
}

/// Red-check: the facts it is shared with stay those of the first window's state.
/// ```diff
/// src/web_page.rs
/// -            Ok(held) => Self::held(ctx, held.clone()),
/// +            Ok(_) => self.clone(),
/// ```
#[test]
fn a_page_of_one_windows_state_is_shown_in_another_and_outlives_that_state() {
    let engine = ScriptedEngine::new();
    let window = || HeadlessWindow::new(200, 100).with_native_views();
    let mut host = HeadlessHost::with_plugin(window(), &Pages(engine.clone()));
    let page = Rc::default();
    host.attach(&Opens(Rc::clone(&page)))
        .expect("a fresh host has no root");
    let frames = |host: &mut HeadlessHost| {
        for _ in 0..6 {
            let _ = host.pump(Duration::from_millis(16));
        }
    };
    frames(&mut host);

    let page = page.take().expect("the first window's state opened it");
    let other = host.open_window(window());
    let titles = Rc::new(RefCell::new(Vec::new()));
    let shows = ShowsWhatIsThere {
        page,
        titles: Rc::clone(&titles),
    };
    host.attach_to(other, &shows).expect("a fresh window");
    frames(&mut host);
    assert_eq!(engine.pages().len(), 1);
    assert_eq!(
        titles.borrow().last(),
        Some(&EngineValue::Is("/help".into()))
    );

    let first = host.primary_window();
    assert!(host.request_close(first, flui_view::CloseReason::User));
    frames(&mut host);
    engine
        .page()
        .navigate(GUIDE, GoingBy::Link { pressed: true });
    frames(&mut host);
    assert_eq!(
        titles.borrow().last(),
        Some(&EngineValue::Is("/guide".into()))
    );
}

/// A widget that is given another page shows that one, and lets go of the first.
///
/// Red-check: go on with the page of before.
/// ```diff
/// src/web_page.rs
/// -            self.begin(new_view);
/// ```
#[test]
fn a_widget_shows_the_page_it_is_given() {
    let is_second = Rc::new(Cell::new(false));
    let second = Rc::clone(&is_second);
    let mut scene = Scene::open(ScriptedEngine::new(), move |pages| {
        WebView::new(&pages[usize::from(second.get())]).boxed()
    });
    assert_eq!(scene.engine.pages().len(), 1, "the other one is not shown");
    let engine = scene.engine.page();
    let _ = engine.take_calls();

    is_second.set(true);
    scene.rebuild();
    assert_eq!(engine.take_calls(), [PageCall::Rested]);
    let target = PageCall::Go(PageTarget::Address(url(OTHER)));
    let calls = scene.engine.page().take_calls();
    assert_eq!(calls, [PageCall::Placed, target]);

    is_second.set(false);
    scene.rebuild();
    assert_eq!(engine.take_calls(), [PageCall::Placed]);
}

/// Red-check: make `WebPage::stop` do nothing.
/// ```diff
/// src/web_page.rs
/// -        self.step(PageStep::Stop);
/// ```
#[test]
fn the_commands_and_the_keyboard_of_the_application_reach_the_page() {
    let node = FocusNode::new();
    let of_the_view = Rc::clone(&node);
    let mut scene = Scene::open(ScriptedEngine::new(), move |[page, _]| {
        WebView::new(page)
            .focus_node(Rc::clone(&of_the_view))
            .boxed()
    });
    let engine = scene.engine.page();
    let _ = engine.take_calls();
    let _ = node.request_focus();
    scene.settle();
    assert_eq!(engine.take_calls(), [PageCall::Focused(FocusSide::Start)]);
    node.unfocus();
    scene.settle();
    assert_eq!(engine.take_calls(), [PageCall::Unfocused]);

    scene.page.show_text("<p>Offline").expect("a short text");
    scene.settle();
    scene.page.go_back();
    scene.page.go_forward();
    scene.page.stop();
    scene.settle();
    let step = PageCall::Step;
    assert_eq!(
        engine.take_calls(),
        [
            PageCall::Go(PageTarget::Text("<p>Offline".into())),
            step(PageStep::Back),
            step(PageStep::Forward),
            step(PageStep::Stop),
        ]
    );
}
