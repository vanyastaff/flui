use flui::material::FilledButton;
use flui::platform::native_view::{
    MountedNativeView, NativeViewError, NativeViewMounting, NativeViewSource,
};
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::stage;

shows!(NativeView);

/// A control of the system's inside the interface.
#[cfg(target_arch = "wasm32")]
fn control(mounting: &NativeViewMounting) -> Result<Box<dyn MountedNativeView>, NativeViewError> {
    Ok(Box::new(web::field(mounting)?))
}

#[cfg(target_vendor = "apple")]
fn control(mounting: &NativeViewMounting) -> Result<Box<dyn MountedNativeView>, NativeViewError> {
    Ok(Box::new(apple::picker(mounting)?))
}

/// Windows has no control that draws into a visual but Edge's, and the page of `WebView` shows it.
#[cfg(not(any(target_arch = "wasm32", target_vendor = "apple")))]
fn control(_mounting: &NativeViewMounting) -> Result<Box<dyn MountedNativeView>, NativeViewError> {
    Err(NativeViewError::Platform(
        "the gallery has no control for this system".to_owned(),
    ))
}

#[cfg(target_vendor = "apple")]
mod apple {
    use flui::platform::native_view::{
        FocusSide, MountedNativeView, NativeViewError, NativeViewMounting,
    };
    use objc2::MainThreadOnly;
    use objc2::rc::Retained;
    #[cfg(target_os = "macos")]
    use objc2_app_kit::{
        NSAutoresizingMaskOptions as Resizing, NSDatePicker as DatePicker, NSView as View,
    };
    #[cfg(target_os = "ios")]
    use objc2_ui_kit::{
        UIDatePicker as DatePicker, UIView as View, UIViewAutoresizing as Resizing,
    };

    /// The system's control for a date, which goes with this.
    pub(super) struct PlatformControl(Retained<DatePicker>);

    impl Drop for PlatformControl {
        fn drop(&mut self) {
            self.0.removeFromSuperview();
        }
    }

    impl MountedNativeView for PlatformControl {
        fn focus(&mut self, _from: FocusSide) {
            #[cfg(target_os = "macos")]
            if let Some(window) = self.0.window() {
                let _ = window.makeFirstResponder(Some(&self.0));
            }
            #[cfg(target_os = "ios")]
            let _ = self.0.becomeFirstResponder();
        }
    }

    pub(super) fn picker(
        mounting: &NativeViewMounting,
    ) -> Result<PlatformControl, NativeViewError> {
        let container = mounting.container.get::<Retained<View>>().ok_or_else(|| {
            NativeViewError::Platform("the window holds no view of the system's".to_owned())
        })?;
        let picker =
            DatePicker::initWithFrame(DatePicker::alloc(container.mtm()), container.bounds());
        #[cfg(target_os = "macos")]
        picker.setAutoresizingMask(Resizing::ViewWidthSizable | Resizing::ViewHeightSizable);
        #[cfg(target_os = "ios")]
        picker.setAutoresizingMask(Resizing::FlexibleWidth | Resizing::FlexibleHeight);
        container.addSubview(&picker);
        mounting.events.ready();
        Ok(PlatformControl(picker))
    }
}

#[cfg(target_arch = "wasm32")]
mod web {
    use flui::platform::native_view::{
        FocusSide, MountedNativeView, NativeViewError, NativeViewMounting,
    };
    use wasm_bindgen::prelude::*;

    /// The browser's field of many lines, which the container takes along.
    pub(super) struct PlatformControl(web_sys::HtmlElement);

    impl MountedNativeView for PlatformControl {
        fn focus(&mut self, _from: FocusSide) {
            let _ = self.0.focus();
        }
    }

    pub(super) fn field(mounting: &NativeViewMounting) -> Result<PlatformControl, NativeViewError> {
        put(mounting).map_err(|error| NativeViewError::Platform(format!("{error:?}")))
    }

    fn put(mounting: &NativeViewMounting) -> Result<PlatformControl, JsValue> {
        let container = mounting.container.get::<web_sys::HtmlElement>();
        let container = container.ok_or("the window holds no element")?;
        let document = container.owner_document().ok_or("out of the page")?;
        let field: web_sys::HtmlElement = document.create_element("textarea")?.unchecked_into();
        field.set_attribute("aria-label", "A field of the browser's")?;
        let style = "box-sizing:border-box;width:100%;height:100%;resize:none";
        field.set_attribute("style", style)?;
        container.append_child(&field)?;
        mounting.events.ready();
        Ok(PlatformControl(field))
    }
}

/// The control among three buttons.
#[derive(Clone, StatefulView)]
struct Between;

struct Pressed {
    source: NativeViewSource,
    times: Signal<u32>,
}

impl StatefulView for Between {
    type State = Pressed;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        Pressed {
            source: NativeViewSource::new(|mounting| control(&mounting)),
            times: ctx.signal(0),
        }
    }
}

impl ViewState<Between> for Pressed {
    fn build(&self, _view: &Between, ctx: &dyn BuildContext) -> impl IntoView {
        let control = NativeView::new(self.source.clone())
            .placeholder(Text::new("The gallery has no view of this system"));
        among_buttons(control, self.times, ctx)
    }
}

/// `view` between two buttons, with a third over it, and how often they were pressed.
pub(super) fn among_buttons(
    view: impl IntoView,
    times: Signal<u32>,
    ctx: &dyn BuildContext,
) -> impl IntoView {
    let press = move |label: &'static str| {
        FilledButton::new(Text::new(label))
            .on_pressed(move |ctx| times.update(ctx, |times| *times += 1))
    };
    let over = Stack::new((
        Positioned::fill(view),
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

pub(super) const PAGE: Page = Page {
    slug: "native-view",
    title: "NativeView",
    summary: "Shows a view of the system inside the interface: a control, a map, a player.",
    shows: SHOWS,
    stories: &[Story {
        name: "A control under a button, and Tab through the four",
        build: || stage::left(Between),
    }],
};
