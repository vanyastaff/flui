//! `WebKit`'s view and the calls on it that its bindings have for macOS alone.

use block2::{DynBlock, RcBlock};
use flui_platform::native_view::FocusSide;
#[cfg(target_os = "ios")]
use objc2::MainThreadMarker;
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyObject, NSObjectProtocol as _, Sel};
use objc2::{MainThreadOnly, extern_class, extern_methods, sel};
#[cfg(target_os = "macos")]
use objc2_app_kit::{
    NSAutoresizingMaskOptions as Resizing, NSResponder as Responder, NSView as View,
};
use objc2_foundation::{
    NSError, NSKeyValueObservingOptions, NSObject, NSObjectNSKeyValueObserverRegistration as _,
    NSRect, NSString, NSURL, NSURLRequest, ns_string,
};
#[cfg(target_os = "ios")]
use objc2_ui_kit::{
    UIResponder as Responder, UIScrollView, UIScrollViewContentInsetAdjustmentBehavior,
    UIView as View, UIViewAutoresizing as Resizing,
};
use objc2_web_kit::{
    WKBackForwardList, WKBackForwardListItem, WKContentWorld, WKNavigation, WKWebViewConfiguration,
};

use super::words;

#[link(name = "WebKit", kind = "framework")]
unsafe extern "C" {}

/// What a page's native container holds, as every host of Apple's has it.
pub(super) type Container = View;

/// What the page is told by, in the order of [`observed`].
const OBSERVED: usize = 4;

/// The properties that are what the page is.
fn observed() -> [&'static NSString; OBSERVED] {
    [
        ns_string!("title"),
        ns_string!("URL"),
        ns_string!("canGoBack"),
        ns_string!("canGoForward"),
    ]
}

/// Ends once the document was read, as soon as something of it may be seen.
const UNTIL_READ: &str = "if (document.readyState === 'loading')
    await new Promise((read) => addEventListener('DOMContentLoaded', read, { once: true }));";

extern_class!(
    // SAFETY: the class is a view of the system's, used on the main thread as every one is.
    #[unsafe(super(View, Responder, NSObject))]
    #[thread_kind = MainThreadOnly]
    pub(super) struct WKWebView;
);

/// The methods as `WKWebView.h` declares them.
#[expect(non_snake_case, reason = "Objective-C's own names")]
impl WKWebView {
    extern_methods!(
        #[unsafe(method(initWithFrame:configuration:))]
        fn initWithFrame_configuration(
            this: Allocated<Self>,
            frame: NSRect,
            configuration: &WKWebViewConfiguration,
        ) -> Retained<Self>;

        /// It is held weakly, and is an object of the main thread.
        #[unsafe(method(setNavigationDelegate:))]
        fn setNavigationDelegate(&self, delegate: Option<&AnyObject>);

        /// As [`setNavigationDelegate`](Self::setNavigationDelegate).
        #[unsafe(method(setUIDelegate:))]
        fn setUIDelegate(&self, delegate: Option<&AnyObject>);

        #[cfg(target_os = "macos")]
        #[unsafe(method(setAllowsLinkPreview:))]
        fn setAllowsLinkPreview(&self, allows: bool);

        #[unsafe(method(loadRequest:))]
        fn loadRequest(&self, request: &NSURLRequest) -> Option<Retained<WKNavigation>>;

        #[unsafe(method(loadHTMLString:baseURL:))]
        fn loadHTMLString_baseURL(
            &self,
            text: &NSString,
            base: Option<&NSURL>,
        ) -> Option<Retained<WKNavigation>>;

        #[unsafe(method(URL))]
        fn URL(&self) -> Option<Retained<NSURL>>;

        #[unsafe(method(title))]
        fn title(&self) -> Option<Retained<NSString>>;

        #[unsafe(method(canGoBack))]
        pub(super) fn canGoBack(&self) -> bool;

        #[unsafe(method(canGoForward))]
        pub(super) fn canGoForward(&self) -> bool;

        #[unsafe(method(backForwardList))]
        fn backForwardList(&self) -> Retained<WKBackForwardList>;

        #[unsafe(method(goToBackForwardListItem:))]
        fn goToBackForwardListItem(
            &self,
            item: &WKBackForwardListItem,
        ) -> Option<Retained<WKNavigation>>;

        #[unsafe(method(goBack))]
        fn goBack(&self) -> Option<Retained<WKNavigation>>;

        #[unsafe(method(goForward))]
        fn goForward(&self) -> Option<Retained<WKNavigation>>;

        #[unsafe(method(reload))]
        fn reload(&self) -> Option<Retained<WKNavigation>>;

        #[unsafe(method(stopLoading))]
        pub(super) fn stopLoading(&self);

        #[unsafe(method(evaluateJavaScript:completionHandler:))]
        fn evaluateJavaScript_completionHandler(
            &self,
            script: &NSString,
            done: Option<&DynBlock<dyn Fn(*mut AnyObject, *mut NSError)>>,
        );

        /// From macOS 12 and iOS 15.
        #[unsafe(method(setAllMediaPlaybackSuspended:completionHandler:))]
        fn setAllMediaPlaybackSuspended_completionHandler(
            &self,
            suspended: bool,
            done: Option<&DynBlock<dyn Fn()>>,
        );

        /// From macOS 11 and iOS 14.
        #[unsafe(method(callAsyncJavaScript:arguments:inFrame:inContentWorld:completionHandler:))]
        fn callAsyncJavaScript_arguments_inFrame_inContentWorld_completionHandler(
            &self,
            body: &NSString,
            arguments: Option<&AnyObject>,
            frame: Option<&AnyObject>,
            world: &WKContentWorld,
            done: Option<&DynBlock<dyn Fn(*mut AnyObject, *mut NSError)>>,
        );
    );

    #[cfg(target_os = "ios")]
    extern_methods!(
        #[unsafe(method(scrollView))]
        fn scrollView(&self) -> Retained<UIScrollView>;
    );
}

impl WKWebView {
    /// A view of `WebKit`'s own class.
    #[cfg(target_os = "ios")]
    pub(super) fn made(
        main: MainThreadMarker,
        configuration: &WKWebViewConfiguration,
    ) -> Retained<Self> {
        Self::initWithFrame_configuration(Self::alloc(main), NSRect::ZERO, configuration)
    }

    /// Has it fill what it is put into, and take nothing that no rule is asked about.
    pub(super) fn prepare(&self) {
        #[cfg(target_os = "macos")]
        {
            // A link's preview is fetched.
            self.setAllowsLinkPreview(false);
            self.setAutoresizingMask(Resizing::ViewWidthSizable | Resizing::ViewHeightSizable);
            // No file dropped on it opens in it.
            self.unregisterDraggedTypes();
        }
        #[cfg(target_os = "ios")]
        {
            self.setAutoresizingMask(Resizing::FlexibleWidth | Resizing::FlexibleHeight);
            // The interface laid it out beside what the system covers.
            (self.scrollView()).setContentInsetAdjustmentBehavior(
                UIScrollViewContentInsetAdjustmentBehavior::Never,
            );
        }
    }

    fn has(&self, method: Sel) -> bool {
        self.respondsToSelector(method)
    }

    /// Has `delegate` hear of everything. It is let go of by [`forget`](Self::forget).
    pub(super) fn tell(&self, delegate: &NSObject) {
        self.setNavigationDelegate(Some(delegate));
        self.setUIDelegate(Some(delegate));
        for key in observed() {
            // SAFETY: `delegate` implements `observeValueForKeyPath:ofObject:change:context:`, and
            // is taken away before it or the view goes (`forget`). It has no other observation, so
            // the context is null.
            unsafe {
                self.addObserver_forKeyPath_options_context(
                    delegate,
                    key,
                    NSKeyValueObservingOptions::empty(),
                    std::ptr::null_mut(),
                );
            }
        }
    }

    /// Undoes [`tell`](Self::tell), once.
    pub(super) fn forget(&self, delegate: &NSObject) {
        self.setNavigationDelegate(None);
        self.setUIDelegate(None);
        for key in observed() {
            // SAFETY: `tell` added the observer for this key.
            unsafe { self.removeObserver_forKeyPath(delegate, key) };
        }
    }

    /// Goes to `address`; `false` for one the system has no word for.
    pub(super) fn load(&self, address: &str) -> bool {
        let address = NSURL::URLWithString(&NSString::from_str(address));
        let going =
            address.and_then(|address| self.loadRequest(&NSURLRequest::requestWithURL(&address)));
        going.is_some()
    }

    /// Shows `text`, of nobody's origin.
    pub(super) fn load_text(&self, text: &str) -> bool {
        let text = NSString::from_str(text);
        self.loadHTMLString_baseURL(&text, None).is_some()
    }

    /// Goes back; `false` where there is nothing before.
    pub(super) fn go_back(&self) -> bool {
        self.goBack().is_some()
    }

    /// Goes forward; `false` where there is nothing after.
    pub(super) fn go_forward(&self) -> bool {
        self.goForward().is_some()
    }

    /// The page that was shown before a text is: `WebKit` puts no text into its history, and calls
    /// the page behind it the current one still.
    pub(super) fn behind_a_text(&self) -> Option<Retained<WKBackForwardListItem>> {
        // SAFETY: a getter of an object of the main thread.
        unsafe { self.backForwardList().currentItem() }
    }

    /// Goes back from a text; `false` where there is nothing behind it.
    pub(super) fn go_behind_a_text(&self) -> bool {
        let behind = self.behind_a_text();
        behind.is_some_and(|item| self.goToBackForwardListItem(&item).is_some())
    }

    /// Asks the document that is there for its address.
    pub(super) fn where_it_is(&self, told: impl Fn(String) + 'static) {
        let done = RcBlock::new(move |address: *mut AnyObject, _: *mut NSError| {
            // SAFETY: an object that lives through the call, or null.
            let address = unsafe { address.as_ref() };
            if let Some(address) = address.and_then(|address| address.downcast_ref::<NSString>()) {
                told(address.to_string());
            }
        });
        self.evaluateJavaScript_completionHandler(ns_string!("location.href"), Some(&done));
    }

    pub(super) fn load_again(&self) {
        let _ = self.reload();
    }

    /// The address of what is shown, or of what is on its way; empty for none.
    pub(super) fn uri(&self) -> String {
        uri(self.URL().as_deref())
    }

    /// The page's own title; empty for none.
    pub(super) fn name(&self) -> String {
        self.title()
            .map_or_else(String::new, |title| title.to_string())
    }

    /// Its films and sounds stop, or go on where they were stopped.
    pub(super) fn rest_media(&self, rests: bool) {
        if self.has(sel!(setAllMediaPlaybackSuspended:completionHandler:)) {
            self.setAllMediaPlaybackSuspended_completionHandler(rests, None);
        } else if rests {
            // They stay stopped, and those of a frame go on.
            let stop = ns_string!(
                "document.querySelectorAll('audio, video').forEach((one) => one.pause())"
            );
            self.evaluateJavaScript_completionHandler(stop, None);
        }
    }

    /// Calls `read` once the document that is shown was read, or went. Never on a system without
    /// such a call.
    pub(super) fn once_read(&self, read: impl Fn() + 'static) {
        if !self.has(sel!(callAsyncJavaScript:arguments:inFrame:inContentWorld:completionHandler:))
        {
            return;
        }
        let done = RcBlock::new(move |_: *mut AnyObject, _: *mut NSError| read());
        // SAFETY: a getter of the class, on the main thread.
        let ours = unsafe { WKContentWorld::defaultClientWorld(self.mtm()) };
        self.callAsyncJavaScript_arguments_inFrame_inContentWorld_completionHandler(
            &NSString::from_str(UNTIL_READ),
            None,
            None,
            &ours,
            Some(&done),
        );
    }

    /// The keyboard goes into the page, to its first stop or its last.
    #[cfg(target_os = "macos")]
    pub(super) fn take_keyboard(&self, from: FocusSide) {
        let Some(window) = self.window() else { return };
        // `WebKit` goes to a stop of the page only where the window says which way Tab went, and it
        // does as it goes from one view to the next. So it goes from one that is there for this.
        let beside = View::new(self.mtm());
        // SAFETY: plain messages to live views; AppKit keeps the neighbours weakly.
        unsafe {
            match from {
                FocusSide::Start => {
                    beside.setNextKeyView(Some(self));
                    window.selectKeyViewFollowingView(&beside);
                    beside.setNextKeyView(None);
                }
                FocusSide::End => {
                    let after = self.nextKeyView();
                    self.setNextKeyView(Some(&beside));
                    window.selectKeyViewPrecedingView(&beside);
                    self.setNextKeyView(after.as_deref());
                }
            }
        }
        let first = window.firstResponder();
        let is_here = (first.and_then(|first| first.downcast::<View>().ok()))
            .is_some_and(|first| first.isDescendantOf(self));
        if !is_here {
            let _ = window.makeFirstResponder(Some(self));
        }
    }

    /// The keyboard goes into the page.
    #[cfg(target_os = "ios")]
    pub(super) fn take_keyboard(&self, _from: FocusSide) {
        let _ = self.becomeFirstResponder();
    }

    /// Fills `container`, wherever it was.
    pub(super) fn fill(&self, container: &Container) {
        self.setFrame(container.bounds());
        container.addSubview(self);
    }
}

/// The words of an address; empty for none.
pub(super) fn uri(address: Option<&NSURL>) -> String {
    let said = address.and_then(NSURL::absoluteString);
    said.map_or_else(String::new, |uri| words::address(uri.to_string()))
}
