//! Edge's engine over the rows of every engine, and what only it can fail at. Each test starts
//! Edge's own processes, with a folder of its own.

use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use flui_foundation::geometry::Point;
use flui_platform::native_view::{MountedNativeView, NativeContainer, NativeViewMessage};
use flui_platform::testing::{EngineHost, EngineProcess, web_page_conformance};
use flui_platform::web_page::{EngineEnd, EnginePage, WebPageEngine};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND, COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SEPARATOR,
    COREWEBVIEW2_MOUSE_EVENT_KIND, COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS,
    COREWEBVIEW2_PROCESS_KIND, COREWEBVIEW2_PROCESS_KIND_BROWSER,
    COREWEBVIEW2_PROCESS_KIND_RENDERER, ICoreWebView2_3, ICoreWebView2_8, ICoreWebView2_11,
    ICoreWebView2CompositionController, ICoreWebView2ContextMenuRequestedEventArgs,
    ICoreWebView2Controller, ICoreWebView2Environment8,
};
use webview2_com::{
    ContextMenuRequestedEventHandler, CreateCoreWebView2CompositionControllerCompletedHandler,
};
use windows::Win32::Foundation::{CloseHandle, HMODULE, HWND, POINT, RECT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, MSG, MsgWaitForMultipleObjects, PM_REMOVE,
    PeekMessageW, QS_ALLINPUT, TranslateMessage, WINDOW_EX_STYLE, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_RBUTTONDOWN, WM_RBUTTONUP, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};
use windows::core::{BOOL, Error, HSTRING, Interface as _, Result, w};

use super::runtime::Runtime;
use super::{Edge, EdgePage, Page};

/// The left button, among the buttons of a mouse message.
const LEFT: usize = 1;

/// A window whose content is a tree of visuals, as FLUI's is.
struct Window {
    handle: HWND,
    device: IDCompositionDevice,
    root: IDCompositionVisual,
    _target: IDCompositionTarget,
    /// Of the engine whose pages are in it.
    runtime: Rc<Runtime>,
    /// The page that was opened last.
    last: Rc<RefCell<Weak<Page>>>,
}

/// Edge, and which page it opened last.
#[derive(Debug)]
struct Watched {
    edge: Edge,
    last: Rc<RefCell<Weak<Page>>>,
}

impl WebPageEngine for Watched {
    fn asks_where_a_page_goes(&self) -> bool {
        self.edge.asks_where_a_page_goes()
    }

    fn open(&self, end: EngineEnd) -> Box<dyn EnginePage> {
        let page = self.edge.page(end);
        *self.last.borrow_mut() = Rc::downgrade(&page);
        Box::new(EdgePage(page))
    }
}

impl Window {
    fn of(engine: &Edge) -> Self {
        // SAFETY: calls on this thread, whose out-parameters are stack locals; the window is
        // destroyed with this.
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED)
                .ok()
                .expect("an apartment");
            let window = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!("A page of Edge's"),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                0,
                0,
                500,
                400,
                None,
                None,
                None,
                None,
            )
            .expect("a window");
            let mut draws: Option<ID3D11Device> = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_WARP,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&raw mut draws),
                None,
                None,
            )
            .expect("a device");
            let draws: IDXGIDevice = draws.expect("a device").cast().expect("one of DXGI's");
            let device: IDCompositionDevice =
                DCompositionCreateDevice(&draws).expect("a composition");
            let target = device.CreateTargetForHwnd(window, true).expect("a target");
            let root = device.CreateVisual().expect("a visual");
            target.SetRoot(&root).expect("a root");
            Self {
                handle: window,
                device,
                root,
                _target: target,
                runtime: Rc::clone(&engine.runtime),
                last: Rc::default(),
            }
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: the window of this thread that `new` made.
        unsafe { DestroyWindow(self.handle) }.expect("the window was there");
    }
}

/// Runs this thread's messages for `time` at most, and ends with the first.
fn pump(time: Duration) {
    // SAFETY: calls on this thread's queue; `message` is a stack local.
    unsafe {
        MsgWaitForMultipleObjects(None, false, time.as_millis() as u32, QS_ALLINPUT);
        let mut message = MSG::default();
        while PeekMessageW(&raw mut message, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&raw const message);
            DispatchMessageW(&raw const message);
        }
    }
}

impl EngineHost for Window {
    fn pump(&self) {
        pump(Duration::from_millis(5));
    }

    fn container(&self) -> (NativeContainer, f64) {
        // SAFETY: calls on objects of this thread.
        let visual = unsafe {
            let visual = self.device.CreateVisual().expect("a visual");
            (self.root.AddVisual(&visual, true, None)).expect("a child of the root");
            self.device.Commit().expect("a commit");
            visual
        };
        let native = (self.handle, self.device.clone(), visual);
        (NativeContainer::new(native), 1.0)
    }

    fn press(&self, view: &mut dyn MountedNativeView, at: Point<f64>) {
        for (number, held) in [(WM_MOUSEMOVE, 0), (WM_LBUTTONDOWN, LEFT), (WM_LBUTTONUP, 0)] {
            let message = NativeViewMessage::new(number, held, 0, Some(at));
            view.message(&message);
        }
    }

    fn is_asleep(&self, is: bool) -> bool {
        let page = self.last.borrow().upgrade().expect("a page is open");
        let web = page.web.borrow();
        let web = web.as_ref().expect("Edge made it");
        // SAFETY: calls on objects of this thread, whose out-parameters are stack locals.
        let told = unsafe {
            let (mut is_visible, mut is_muted) = (BOOL::default(), BOOL::default());
            let mut is_suspended = BOOL::default();
            let sound: ICoreWebView2_8 = web.core.cast().expect("a new Edge");
            let sleep: ICoreWebView2_3 = web.core.cast().expect("a new Edge");
            (web.controller.IsVisible(&raw mut is_visible)).expect("whether it is visible");
            (sound.IsMuted(&raw mut is_muted)).expect("whether it is muted");
            (sleep.IsSuspended(&raw mut is_suspended)).expect("whether it is suspended");
            [
                !is_visible.as_bool(),
                is_muted.as_bool(),
                is_suspended.as_bool(),
            ]
        };
        told == [is; 3]
    }

    fn end_process(&self, which: EngineProcess) -> bool {
        let wanted = match which {
            EngineProcess::Page => COREWEBVIEW2_PROCESS_KIND_RENDERER,
            EngineProcess::Browser => COREWEBVIEW2_PROCESS_KIND_BROWSER,
        };
        let there = Rc::new(RefCell::new(None));
        let told = Rc::clone(&there);
        let none = Err(Error::empty());
        self.runtime.environment(
            &none,
            Box::new(move |environment| *told.borrow_mut() = environment.ok()),
        );
        let environment = there.take().expect("a page is there");
        // SAFETY: calls on objects of this thread, whose out-parameters are stack locals; each
        // process is one Edge started for this test.
        unsafe {
            let environment: ICoreWebView2Environment8 = environment.cast().expect("a new Edge");
            let all = environment.GetProcessInfos().expect("its processes");
            let mut count = 0;
            all.Count(&raw mut count).expect("their number");
            for at in 0..count {
                let one = all.GetValueAtIndex(at).expect("one of them");
                let (mut kind, mut id) = (COREWEBVIEW2_PROCESS_KIND::default(), 0);
                one.Kind(&raw mut kind).expect("its kind");
                one.ProcessId(&raw mut id).expect("its number");
                if kind == wanted {
                    // The one of a row before may end by itself in the meantime.
                    if let Ok(process) = OpenProcess(PROCESS_TERMINATE, false, id as u32) {
                        let _ = TerminateProcess(process, 1);
                        CloseHandle(process).expect("a handle");
                    }
                }
            }
        }
        true
    }
}

/// An engine whose pages keep what they have in a folder of the test's.
fn engine(name: &str) -> Edge {
    let folder = std::env::temp_dir().join(format!("flui-webview-{name}-{}", std::process::id()));
    Edge {
        runtime: Rc::new(Runtime::default()),
        folder: Ok(HSTRING::from(folder.as_os_str())),
        is_private: true,
    }
}

#[test]
fn edge_is_an_engine_as_every_other() {
    let engine = engine("rows");
    let window = Window::of(&engine);
    let watched = Watched {
        edge: engine,
        last: Rc::clone(&window.last),
    };
    web_page_conformance(watched, &window);
    // Edge's processes end after their last page, and hold the folder until then.
    let end = Instant::now() + Duration::from_secs(1);
    while Instant::now() < end {
        window.pump();
    }
}

/// What Edge offers over a field with a selection and over a link, by its names, and what is left.
///
/// Red-check: leave the menu to Edge, and it prints, saves and opens windows.
/// ```diff
/// src/edge/limits.rs
/// -                navigation::stays_in_the_menu(&text(|name| item.Name(name))?)
/// +                true
/// ```
#[test]
fn the_menu_of_a_page_keeps_what_a_reader_does() {
    let engine = engine("menu");
    let window = Window::of(&engine);
    let offered = Rc::new(RefCell::new(Vec::new()));
    let left = Rc::new(RefCell::new(Vec::new()));
    let web = Rc::new(RefCell::new(None));

    let (before, after, made) = (Rc::clone(&offered), Rc::clone(&left), Rc::clone(&web));
    let parent = window.handle;
    let visual = window.container().0;
    engine.runtime.environment(
        &engine.folder,
        Box::new(move |environment| {
            let environment = environment.expect("Edge's runtime");
            let filled = CreateCoreWebView2CompositionControllerCompletedHandler::create(Box::new(
                move |_, composition: Option<ICoreWebView2CompositionController>| {
                    let composition = composition.expect("a web view");
                    fill(&composition, &visual, &before, &after)?;
                    made.replace(Some(composition));
                    Ok(())
                },
            ));
            // SAFETY: a window of this thread and a handler that owns what it holds.
            unsafe { environment.CreateCoreWebView2CompositionController(parent, &filled) }
                .expect("it is asked for");
        }),
    );
    let until = |what: &str, is_so: &dyn Fn() -> bool| {
        let end = Instant::now() + Duration::from_secs(20);
        while !is_so() {
            assert!(Instant::now() < end, "{what} never came");
            pump(Duration::from_millis(5));
        }
    };
    until("the web view", &|| web.borrow().is_some());
    let composition = web.take().expect("a web view");
    for (over, y, copies) in [("a field", 50, "copy"), ("a link", 150, "copyLinkLocation")] {
        offered.borrow_mut().clear();
        left.borrow_mut().clear();
        let end = Instant::now() + Duration::from_secs(20);
        // The menu of the place before may come yet.
        while !left.borrow().iter().any(|name| name == copies) {
            assert!(Instant::now() < end, "over {over}: {:?}", left.borrow());
            press_right(&composition, POINT { x: 100, y });
            pump(Duration::from_millis(200));
        }
        println!("{over}: {:?} leaves {:?}", offered.borrow(), left.borrow());
        let is_reading = |name: &String| super::navigation::stays_in_the_menu(name);
        assert!(offered.borrow().iter().any(|name| !is_reading(name)));
        let named: Vec<_> = (left.borrow().iter())
            .filter(|name| !name.is_empty())
            .cloned()
            .collect();
        assert!(named.iter().all(is_reading), "{named:?}");

        assert!(!left.borrow()[0].is_empty(), "a separator comes first");
    }
    // SAFETY: a call on an object of this thread, let go of here.
    let closed = unsafe {
        composition
            .cast::<ICoreWebView2Controller>()
            .map(|it| it.Close())
    };
    closed.expect("a controller").expect("it closes");
}

/// The page of the menus: a field whose text is selected, and a link under it.
const MENUS: &str = "<body style='margin:0'>\
    <input id=field value=words autofocus style='position:fixed;left:0;top:0;width:400px;height:100px'>\
    <a href='https://flui.rs/' style='position:fixed;left:0;top:100px;width:400px;height:100px'>there</a>\
    <script>field.select()</script>";

/// Names of a menu, a separator's empty.
fn names(asked: &ICoreWebView2ContextMenuRequestedEventArgs) -> Result<Vec<String>> {
    let mut count = 0;
    let mut names = Vec::new();
    // SAFETY: calls on objects of this thread, whose out-parameters are stack locals.
    unsafe {
        let menu = asked.MenuItems()?;
        menu.Count(&raw mut count)?;
        for at in 0..count {
            let item = menu.GetValueAtIndex(at)?;
            let mut kind = COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND::default();
            item.Kind(&raw mut kind)?;
            names.push(if kind == COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SEPARATOR {
                String::new()
            } else {
                super::text(|name| item.Name(name))?
            });
        }
    }
    Ok(names)
}

fn fill(
    composition: &ICoreWebView2CompositionController,
    visual: &NativeContainer,
    before: &Rc<RefCell<Vec<String>>>,
    after: &Rc<RefCell<Vec<String>>>,
) -> Result<()> {
    type Native = (HWND, IDCompositionDevice, IDCompositionVisual);
    let (before, after) = (Rc::clone(before), Rc::clone(after));
    let offers = ContextMenuRequestedEventHandler::create(Box::new(move |_, asked| {
        before.replace(names(&asked.expect("a menu"))?);
        Ok(())
    }));
    let leaves = ContextMenuRequestedEventHandler::create(Box::new(move |_, asked| {
        let asked = asked.expect("a menu");
        after.replace(names(&asked)?);
        // SAFETY: a call on an object of this thread: no menu is shown.
        unsafe { asked.SetHandled(true) }
    }));
    let mut token = 0;
    let native = visual.get::<Native>().expect("a visual");
    // SAFETY: calls on objects of this thread, whose handlers own what they hold.
    unsafe {
        composition.SetRootVisualTarget(&native.2)?;
        let controller = composition.cast::<ICoreWebView2Controller>()?;
        controller.SetBounds(RECT {
            left: 0,
            top: 0,
            right: 400,
            bottom: 300,
        })?;
        let core = controller.CoreWebView2()?;
        let menus = core.cast::<ICoreWebView2_11>()?;
        menus.add_ContextMenuRequested(&offers, &raw mut token)?;
        super::limits::set(&controller, &core, || {})?;
        menus.add_ContextMenuRequested(&leaves, &raw mut token)?;
        core.NavigateToString(&HSTRING::from(MENUS))
    }
}

fn press_right(web: &ICoreWebView2CompositionController, at: POINT) {
    let keys = COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS(0);
    for number in [WM_MOUSEMOVE, WM_RBUTTONDOWN, WM_RBUTTONUP] {
        let kind = COREWEBVIEW2_MOUSE_EVENT_KIND(number as i32);
        // SAFETY: a call on an object of this thread, with plain values.
        unsafe { web.SendMouseInput(kind, keys, 0, at) }.expect("an event");
    }
}
