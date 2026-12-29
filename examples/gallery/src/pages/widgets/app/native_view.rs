use flui::material::FilledButton;
use flui::platform::native_view::{NativeViewError, NativeViewMounting, NativeViewSource};
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::stage;

shows!(NativeView);

/// A page of the browser's own inside the interface, where the gallery runs in one.
#[cfg(target_arch = "wasm32")]
fn web_page(mounting: NativeViewMounting) -> Result<web::Shown, NativeViewError> {
    web::page(mounting)
}

/// The gallery brings no view of another system.
#[cfg(not(target_arch = "wasm32"))]
fn web_page(_mounting: NativeViewMounting) -> Result<Nothing, NativeViewError> {
    Err(NativeViewError::Platform(
        "the gallery shows a page in a browser only".to_owned(),
    ))
}

#[cfg(not(target_arch = "wasm32"))]
struct Nothing;

#[cfg(not(target_arch = "wasm32"))]
impl flui::platform::native_view::MountedNativeView for Nothing {}

#[cfg(target_arch = "wasm32")]
mod web {
    use flui::platform::native_view::{
        FocusSide, MountedNativeView, NativeViewError, NativeViewMounting,
    };
    use wasm_bindgen::JsCast as _;
    use wasm_bindgen::prelude::*;

    /// Scrolls, takes the keyboard and has a colour of its own.
    const PAGE: &str = "<!doctype html><title>A web page</title>\
        <body style='margin:12px;font:16px sans-serif;background:#0b7285;color:white'>\
        <p>This is the browser's: scroll it, type in it.</p>\
        <label>Name <input></label> <button>Send</button><div style='height:600px'></div>";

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
        frame.set_srcdoc(PAGE);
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
