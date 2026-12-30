//! The browser's engine in a browser (headless Chrome in CI), under pages held as an application
//! holds them. An address is one of the test's own server, which answers any with a page, if only
//! of an error: a frame of the test's own origin is one a test can look into.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use flui_foundation::geometry::Size;
use flui_foundation::sync::CrossThreadMutex;
use flui_platform::capability::{
    CompletionSource, OwnerJob, OwnerPoster, OwnerRetired, OwnerScope, PendingCompletions,
};
use flui_platform::http::HttpUrl;
use flui_platform::native_view::{
    MountedNativeView, NativeContainer, NativeViewEvents, NativeViewMounting, NativeViewReport,
};
use flui_platform::web_page::{
    HeldPage, Loading, PageEngine, PageFacts, PageMessage, PageShowing, PageStep, PageTarget,
    WebPageRules, WebPages,
};
use js_sys::{Function, Promise, Reflect};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast as _, JsValue};
use wasm_bindgen_futures::JsFuture;
use wasm_bindgen_test::{wasm_bindgen_test, wasm_bindgen_test_configure};
use web_sys::{Document, HtmlElement, HtmlIFrameElement, MessageEvent, Window};

use super::Frames;

wasm_bindgen_test_configure!(run_in_browser);

type Jobs = Arc<CrossThreadMutex<Vec<OwnerJob>>>;

/// An owner whose turns are the test's.
struct Scene {
    jobs: Jobs,
    pending: PendingCompletions,
    pages: WebPages,
}

impl Scene {
    fn new() -> Self {
        let jobs = Jobs::default();
        let queue = Arc::clone(&jobs);
        let poster = OwnerPoster::new(move |job| {
            queue.lock().push(job);
            Ok::<_, OwnerRetired>(())
        });
        let pending = PendingCompletions::new();
        let completions = CompletionSource::new(poster, pending.clone());
        Self {
            jobs,
            pending,
            pages: WebPages::new(Frames, completions),
        }
    }

    fn open(&self, target: PageTarget, rules: WebPageRules) -> HeldPage {
        self.pages.open(target, rules, None).expect("a short text")
    }

    fn turn(&self) {
        for _ in 0..4 {
            let jobs = std::mem::take(&mut *self.jobs.lock());
            let scope = OwnerScope::new(&self.pending);
            for job in jobs {
                job.run(&scope);
            }
        }
    }

    /// Turns until `is_so`, for three seconds at most.
    async fn until(&self, what: &str, is_so: impl Fn() -> bool) {
        for _ in 0..300 {
            self.turn();
            if is_so() {
                return;
            }
            wait(10).await;
        }
        panic!("in three seconds: {what}");
    }

    async fn finished(&self, page: &HeldPage) {
        let is_there = || page.state().loading == Loading::Finished;
        self.until("the page is there", is_there).await;
    }
}

/// A view of the page's, in an element of the test's document.
struct View {
    /// Dropped before its container, as a window does.
    mounted: Option<Box<dyn MountedNativeView>>,
    showing: PageShowing,
    container: HtmlElement,
    reports: Arc<CrossThreadMutex<Vec<NativeViewReport>>>,
}

impl View {
    fn of(showing: PageShowing) -> Self {
        let container: HtmlElement =
            (document().create_element("div").expect("an element")).unchecked_into();
        let style = "position:relative;width:300px;height:200px";
        container.set_attribute("style", style).expect("a style");
        let body = document().body().expect("a body");
        body.append_child(&container).expect("a child");
        let (_, source) = showing.view().expect("it is this one's to show");
        let reports = Arc::new(CrossThreadMutex::new(Vec::new()));
        let told = Arc::clone(&reports);
        let mounted = source.mount(NativeViewMounting::new(
            NativeContainer::new(container.clone()),
            Size::new(300.0, 200.0),
            1.0,
            NativeViewEvents::new(move |report| told.lock().push(report)),
        ));
        Self {
            mounted: Some(mounted.expect("the browser has frames")),
            showing,
            container,
            reports,
        }
    }

    fn is_ready(&self) -> bool {
        self.reports.lock().contains(&NativeViewReport::Ready)
    }

    /// The one frame in it.
    fn frame(&self) -> HtmlIFrameElement {
        let children = self.container.children();
        assert_eq!(children.length(), 1, "a page is one frame");
        children.item(0).expect("a child").unchecked_into()
    }

    fn window(&self) -> Window {
        self.frame().content_window().expect("a frame of a window")
    }
}

impl Drop for View {
    fn drop(&mut self) {
        self.mounted = None;
        self.container.remove();
    }
}

fn window() -> Window {
    web_sys::window().expect("a page")
}

fn document() -> Document {
    window().document().expect("a document")
}

async fn wait(milliseconds: i32) {
    let waited = Promise::new(&mut |done, _| {
        let set =
            window().set_timeout_with_callback_and_timeout_and_arguments_0(&done, milliseconds);
        set.expect("a timer");
    });
    JsFuture::from(waited).await.expect("a timer ends");
}

fn origin() -> String {
    window().location().origin().expect("an origin")
}

fn address(path: &str) -> HttpUrl {
    HttpUrl::try_new(&format!("{}/{path}", origin())).expect("the server's address")
}

fn at(path: &str) -> PageTarget {
    PageTarget::Address(address(path))
}

fn run_in(window: &Window, script: &str) {
    let eval: Function = Reflect::get(window, &"eval".into())
        .expect("a window of this origin")
        .unchecked_into();
    eval.call1(window, &script.into()).expect(script);
}

fn mark_of(window: &Window) -> Option<String> {
    let mark = Reflect::get(window, &"mark".into()).ok()?;
    mark.as_string()
}

/// A frame that is sent on to the next address leaves the browser's own "back" to go through it.
#[wasm_bindgen_test]
async fn a_page_is_one_frame_that_leaves_no_trace_in_the_browsers_history() {
    let scene = Scene::new();
    let entries = || window().history().and_then(|history| history.length()).ok();
    let before = entries();
    let page = scene.open(at("one"), WebPageRules::new().anywhere());
    let view = View::of(page.showing());
    view.showing.label("Help");
    scene.finished(&page).await;
    assert!(view.is_ready());
    assert_eq!(view.frame().src(), address("one").as_str());
    assert_eq!(view.frame().title(), "Help");
    view.showing.label("Guide");
    let holds = view.frame().get_attribute("sandbox").expect("a sandbox");
    let mut holds: Vec<_> = holds.split(' ').collect();
    holds.sort_unstable();
    assert_eq!(holds, ["allow-forms", "allow-same-origin", "allow-scripts"]);
    assert_eq!(page.state().facts, PageFacts::never());

    page.show(at("two")).expect("no text");
    scene.turn();
    assert_eq!(page.state().loading, Loading::Started);
    scene.finished(&page).await;
    assert_eq!(view.frame().src(), address("two").as_str());
    assert_eq!(
        view.frame().title(),
        "Guide",
        "another frame, the same name"
    );
    assert_eq!(entries(), before);

    run_in(&view.window(), "window.mark = 'before'");
    page.step(PageStep::Reload);
    scene.turn();
    scene.finished(&page).await;
    assert_eq!(mark_of(&view.window()), None, "it was loaded again");
}

/// The application's own window and a frame inside the page have its origin here, and do not speak
/// for it.
#[wasm_bindgen_test]
async fn a_page_is_heard_from_its_own_window_alone() {
    let scene = Scene::new();
    let rules = WebPageRules::new().anywhere().hears(&address(""));
    let page = scene.open(at("one"), rules);
    let view = View::of(page.showing());
    scene.finished(&page).await;

    window()
        .post_message(&"from the application".into(), "*")
        .expect("a message");
    let inside = "const frame = document.createElement('iframe');
        document.documentElement.append(frame);
        frame.contentWindow.eval(\"top.postMessage('from a frame inside', '*')\");
        top.postMessage({ no: 'text' }, '*');
        top.postMessage('hi', '*');
        top.postMessage('a'.repeat(65537), '*');
        top.postMessage('last', '*');";
    // The runner of the tests may have put them in a frame of its own.
    run_in(
        &view.window(),
        &inside
            .replace("top.", "parent.")
            .replace("\"parent.", "\"parent.parent."),
    );
    scene
        .until("two were heard", || page.state().waiting == 2)
        .await;
    let said = std::iter::from_fn(|| page.take_message());
    let said: Vec<_> = said
        .map(|PageMessage { origin, text, .. }| (origin, text))
        .collect();
    let by_the_page = |text: &str| (origin().into(), text.into());
    assert_eq!(said, [by_the_page("hi"), by_the_page("last")]);
    assert_eq!(page.state().dropped, 1, "the long one");
}

/// With the sandbox of an address it would read the application's document.
#[wasm_bindgen_test]
async fn a_text_has_an_origin_of_nobodys_and_is_not_heard() {
    let said = Rc::new(Cell::new(None));
    let hears = Rc::clone(&said);
    let heard = Closure::<dyn FnMut(MessageEvent)>::new(move |event: MessageEvent| {
        hears.set(Some((event.origin(), event.data().as_string())));
    });
    let listener = heard.as_ref().unchecked_ref();
    window()
        .add_event_listener_with_callback("message", listener)
        .expect("a listener");

    let scene = Scene::new();
    let text = "<script>let reads = 'nothing';
        try { reads = parent.document.title + '!'; } catch {}
        parent.postMessage(reads, '*');</script>";
    let rules = WebPageRules::new().anywhere().hears(&address(""));
    let page = scene.open(PageTarget::Text(text.into()), rules);
    let _view = View::of(page.showing());
    scene.finished(&page).await;
    let is_said = || {
        let told = said.take();
        let is_so = told.is_some();
        said.set(told);
        is_so
    };
    scene.until("the page spoke", is_said).await;
    assert_eq!(
        said.take(),
        Some(("null".to_owned(), Some("nothing".to_owned())))
    );
    assert_eq!((page.state().waiting, page.state().dropped), (0, 0));
    window()
        .remove_event_listener_with_callback("message", listener)
        .expect("a listener");
}

/// What the user wrote in a page is there again: a frame put elsewhere by `append_child` loads anew.
#[wasm_bindgen_test]
async fn a_page_off_the_screen_is_kept_where_the_browser_can() {
    let scene = Scene::new();
    let page = scene.open(at("one"), WebPageRules::new().anywhere());
    let view = View::of(page.showing());
    scene.finished(&page).await;
    run_in(&view.window(), "window.mark = 'kept'");

    drop(view);
    scene.turn();
    assert_eq!(page.state().engine, PageEngine::Live);
    let hidden = document()
        .query_selector("body > [inert] > iframe")
        .expect("a selector");
    let hidden = hidden
        .expect("the frame rests")
        .unchecked_into::<HtmlElement>();
    assert_eq!((hidden.offset_width(), hidden.offset_height()), (300, 200));

    let view = View::of(page.showing());
    assert!(view.is_ready(), "it has something to show at once");
    assert_eq!(mark_of(&view.window()).as_deref(), Some("kept"));
    // The one that shows it next has it, and the view it left takes nothing with it.
    let next = View::of(page.showing());
    drop(view);
    assert_eq!(mark_of(&next.window()).as_deref(), Some("kept"));
    assert!(next.showing.view().is_some());
    assert!(
        document()
            .query_selector("[inert]")
            .expect("a selector")
            .is_none()
    );

    // A browser that cannot move a frame alive ends its page, and the next view has it anew.
    let element = Reflect::get(&window(), &"Element".into()).expect("a class");
    let elements = Reflect::get(&element, &"prototype".into()).expect("its prototype");
    let had = Reflect::get(&elements, &"moveBefore".into()).expect("Chrome has it");
    Reflect::set(&elements, &"moveBefore".into(), &JsValue::UNDEFINED).expect("a method");
    drop(next);
    scene.turn();
    let lost = page.state().engine;
    let view = View::of(page.showing());
    scene.finished(&page).await;
    let mark = mark_of(&view.window());
    Reflect::set(&elements, &"moveBefore".into(), &had).expect("a method");
    assert!(matches!(lost, PageEngine::Lost(_)), "{lost:?}");
    assert_eq!(mark, None);
}

#[wasm_bindgen_test]
async fn a_page_that_is_stopped_before_it_came_does_not_come() {
    let scene = Scene::new();
    let page = scene.open(at("one"), WebPageRules::new().anywhere());
    let view = View::of(page.showing());
    scene.turn();
    assert_eq!(page.state().loading, Loading::Started);
    page.step(PageStep::Stop);
    assert_eq!(view.container.child_element_count(), 0);
    wait(100).await;
    scene.turn();
    assert_eq!(page.state().loading, Loading::Idle);

    // Dropped, it takes its frame along.
    page.step(PageStep::Reload);
    scene.finished(&page).await;
    drop(view);
    drop(page);
    assert_eq!(
        document()
            .query_selector_all("iframe")
            .expect("a selector")
            .length(),
        0
    );
}
