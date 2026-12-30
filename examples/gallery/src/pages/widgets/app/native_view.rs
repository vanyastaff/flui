use flui::material::FilledButton;
use flui::platform::native_view::{NativeViewError, NativeViewMounting, NativeViewSource};
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::stage;

#[cfg(windows)]
mod edge;

shows!(NativeView);

/// Scrolls, takes the keyboard and has a colour of its own.
#[cfg(any(target_arch = "wasm32", target_vendor = "apple", windows))]
const HTML: &str = "<!doctype html><title>A web page</title>\
    <meta name=viewport content='width=device-width'>\
    <body style='margin:12px;font:16px sans-serif;background:#0b7285;color:white'>\
    <p>This is the browser's: scroll it, type in it.</p>\
    <label>Name <input></label> <button>Send</button><div style='height:600px'></div>";

/// A page of the system's own browser inside the interface.
#[cfg(target_arch = "wasm32")]
fn web_page(mounting: NativeViewMounting) -> Result<web::Shown, NativeViewError> {
    web::page(mounting)
}

#[cfg(target_vendor = "apple")]
fn web_page(mounting: NativeViewMounting) -> Result<apple::Shown, NativeViewError> {
    apple::page(&mounting)
}

#[cfg(windows)]
fn web_page(mounting: NativeViewMounting) -> Result<edge::Shown, NativeViewError> {
    edge::page(mounting)
}

/// The gallery brings no view of another system.
#[cfg(not(any(target_arch = "wasm32", target_vendor = "apple", windows)))]
fn web_page(_mounting: NativeViewMounting) -> Result<Nothing, NativeViewError> {
    Err(NativeViewError::Platform(
        "the gallery has no page for this system".to_owned(),
    ))
}

#[cfg(not(any(target_arch = "wasm32", target_vendor = "apple", windows)))]
struct Nothing;

#[cfg(not(any(target_arch = "wasm32", target_vendor = "apple", windows)))]
impl flui::platform::native_view::MountedNativeView for Nothing {}

#[cfg(target_vendor = "apple")]
mod apple {
    use flui::platform::native_view::{
        FocusSide, MountedNativeView, NativeViewError, NativeViewMounting,
    };
    use objc2::rc::Retained;
    use objc2::{MainThreadOnly, extern_class, msg_send};
    #[cfg(target_os = "macos")]
    use objc2_app_kit::{
        NSAutoresizingMaskOptions as Resizing, NSResponder as Responder, NSView as View,
    };
    use objc2_foundation::{NSObject, NSString, NSURL};
    #[cfg(target_os = "ios")]
    use objc2_ui_kit::{UIResponder as Responder, UIView as View, UIViewAutoresizing as Resizing};

    #[expect(
        unsafe_code,
        reason = "the framework is linked by an extern block, which has nothing in it"
    )]
    #[link(name = "WebKit", kind = "framework")]
    unsafe extern "C" {}

    // `objc2-web-kit` has the class for macOS alone.
    extern_class!(
        // SAFETY: the class is a view of the system's, used on the main thread as every one is.
        #[unsafe(super(View, Responder, NSObject))]
        #[thread_kind = MainThreadOnly]
        struct WKWebView;
    );

    /// `WebKit`'s view, which goes with this.
    pub(super) struct Shown(Retained<WKWebView>);

    impl Drop for Shown {
        fn drop(&mut self) {
            self.0.removeFromSuperview();
        }
    }

    impl MountedNativeView for Shown {
        fn focus(&mut self, _from: FocusSide) {
            #[cfg(target_os = "macos")]
            if let Some(window) = self.0.window() {
                let _ = window.makeFirstResponder(Some(&self.0));
            }
            #[cfg(target_os = "ios")]
            let _ = self.0.becomeFirstResponder();
        }
    }

    #[expect(
        unsafe_code,
        reason = "WebKit's view is reached through Objective-C messages"
    )]
    pub(super) fn page(mounting: &NativeViewMounting) -> Result<Shown, NativeViewError> {
        let container = mounting.container.get::<Retained<View>>().ok_or_else(|| {
            NativeViewError::Platform("the window holds no view of the system's".to_owned())
        })?;
        let main = container.mtm();
        // SAFETY: an initializer every view has, sent once to the instance just allocated.
        let page: Retained<WKWebView> =
            unsafe { msg_send![WKWebView::alloc(main), initWithFrame: container.bounds()] };
        let html = NSString::from_str(super::HTML);
        // SAFETY: the method takes a string and a URL that may be none; what it answers is
        // autoreleased and not used.
        let _: Option<Retained<NSObject>> =
            unsafe { msg_send![&page, loadHTMLString: &*html, baseURL: None::<&NSURL>] };
        #[cfg(target_os = "macos")]
        page.setAutoresizingMask(Resizing::ViewWidthSizable | Resizing::ViewHeightSizable);
        #[cfg(target_os = "ios")]
        page.setAutoresizingMask(Resizing::FlexibleWidth | Resizing::FlexibleHeight);
        container.addSubview(&page);
        // Its colour shows until the page has come.
        mounting.events.ready();
        Ok(Shown(page))
    }
}

#[cfg(target_arch = "wasm32")]
mod web {
    use flui::platform::native_view::{
        FocusSide, MountedNativeView, NativeViewError, NativeViewMounting,
    };
    use wasm_bindgen::JsCast as _;
    use wasm_bindgen::prelude::*;

    /// The frame, with what listens to it.
    pub(super) struct Shown {
        frame: web_sys::HtmlIFrameElement,
        loaded: Closure<dyn FnMut()>,
    }

    impl Drop for Shown {
        fn drop(&mut self) {
            // The page may still be loading.
            let loaded = self.loaded.as_ref().unchecked_ref();
            let _ = (self.frame).remove_event_listener_with_callback("load", loaded);
        }
    }

    impl MountedNativeView for Shown {
        fn focus(&mut self, from: FocusSide) {
            // One the page does not let have it leaves the keyboard with the interface.
            let _ = self.frame.focus();
            // Shift+Tab goes through the page from its end.
            if from == FocusSide::End
                && let Some(page) = self.frame.content_document()
                && let Ok(Some(last)) = page.query_selector("button")
            {
                let _ = last.unchecked_ref::<web_sys::HtmlElement>().focus();
            }
        }
    }

    pub(super) fn page(mounting: NativeViewMounting) -> Result<Shown, NativeViewError> {
        put(mounting).map_err(|error| NativeViewError::Platform(format!("{error:?}")))
    }

    fn put(mounting: NativeViewMounting) -> Result<Shown, JsValue> {
        let container = mounting.container.get::<web_sys::HtmlElement>();
        let container = container.ok_or("the window holds no element")?;
        let document = container.owner_document().ok_or("out of the page")?;
        let frame: web_sys::HtmlIFrameElement = document.create_element("iframe")?.unchecked_into();
        frame.set_title("A web page");
        let style = "border:0;width:100%;height:100%";
        frame.set_attribute("style", style)?;
        frame.set_srcdoc(super::HTML);
        let loaded = Closure::new(move || mounting.events.ready());
        frame.add_event_listener_with_callback("load", loaded.as_ref().unchecked_ref())?;
        container.append_child(&frame)?;
        Ok(Shown { frame, loaded })
    }
}

/// The page between two buttons, with a third over it.
#[derive(Clone, StatefulView)]
struct Browser;

struct Pressed {
    source: NativeViewSource,
    times: Signal<u32>,
}

impl StatefulView for Browser {
    type State = Pressed;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        Pressed {
            source: NativeViewSource::new(|mounting| Ok(Box::new(web_page(mounting)?))),
            times: ctx.signal(0),
        }
    }
}

impl ViewState<Browser> for Pressed {
    fn build(&self, _view: &Browser, ctx: &dyn BuildContext) -> impl IntoView {
        let times = self.times;
        let press = move |label: &'static str| {
            FilledButton::new(Text::new(label))
                .on_pressed(move |ctx| times.update(ctx, |times| *times += 1))
        };
        let page = NativeView::new(self.source.clone())
            .placeholder(Text::new("This system shows no web page here"));
        let over = Stack::new((
            Positioned::fill(page),
            Positioned::new(press("Over it")).right(8.0).bottom(8.0),
        ));
        Column::new((
            press("Before it"),
            SizedBox::new(320.0, 180.0).child(over),
            press("After it"),
            Text::new(format!("Pressed {}", times.get(ctx))),
        ))
        .cross_axis_alignment(CrossAxisAlignment::Start)
        .spacing(8.0)
    }
}

pub(super) const PAGE: Page = Page {
    slug: "native-view",
    title: "NativeView",
    summary: "Shows a view of the system inside the interface: a web page, a map, a player.",
    shows: SHOWS,
    stories: &[Story {
        name: "A web page under a button, and Tab through the four",
        build: || stage::left(Browser),
    }],
};
