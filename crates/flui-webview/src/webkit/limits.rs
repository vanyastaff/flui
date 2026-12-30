//! What a page may not do in `WebKit`, whoever it is (ADR-0597 §3). What it asks for as it runs is
//! answered by the [`Delegate`](super::delegate::Delegate).

use objc2::rc::Retained;
use objc2::runtime::NSObjectProtocol as _;
use objc2::{MainThreadMarker, MainThreadOnly as _, sel};
use objc2_foundation::NSString;
use objc2_web_kit::{
    WKUserScript, WKUserScriptInjectionTime, WKWebViewConfiguration, WKWebsiteDataStore,
};

#[cfg(target_os = "ios")]
use super::view::WKWebView;

/// What runs in every frame of the page before a script of it.
const BEFORE_THE_PAGE: &str = concat!(
    include_str!("../before_the_page.js"),
    include_str!("before_the_page.js")
);

/// How a page is made. It keeps no cookies past its end if it `is_private`.
///
/// Developer tools, a page's fullscreen, the swipe through its history and the camera are off in
/// `WebKit` until they are asked for.
pub(super) fn configuration(
    main: MainThreadMarker,
    is_private: bool,
) -> Retained<WKWebViewConfiguration> {
    // SAFETY: calls on objects of the main thread, with values of the types they are declared
    // with, and each newer than the oldest system asked for first.
    unsafe {
        let made = WKWebViewConfiguration::new(main);
        let store = if is_private {
            WKWebsiteDataStore::nonPersistentDataStore(main)
        } else {
            WKWebsiteDataStore::defaultDataStore(main)
        };
        made.setWebsiteDataStore(&store);
        // A window is asked for as on every engine, and is the page's own place.
        (made.preferences()).setJavaScriptCanOpenWindowsAutomatically(true);
        if made.respondsToSelector(sel!(setUpgradeKnownHostsToHTTPS:)) {
            // The page goes where it was asked about, and to no other address.
            made.setUpgradeKnownHostsToHTTPS(false);
        }
        #[cfg(target_os = "ios")]
        {
            // A film stays where the page has it, and takes no window over other applications.
            let _: () = objc2::msg_send![&made, setAllowsInlineMediaPlayback: true];
            let _: () = objc2::msg_send![&made, setAllowsPictureInPictureMediaPlayback: false];
        }
        let script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
            WKUserScript::alloc(main),
            &NSString::from_str(BEFORE_THE_PAGE),
            WKUserScriptInjectionTime::AtDocumentStart,
            false,
        );
        made.userContentController().addUserScript(&script);
        made
    }
}

/// The view of a page, with nothing in it.
#[cfg(target_os = "ios")]
pub(super) fn view(
    main: MainThreadMarker,
    configuration: &WKWebViewConfiguration,
) -> Retained<WKWebView> {
    let view = WKWebView::made(main, configuration);
    view.prepare();
    view
}

#[cfg(target_os = "macos")]
pub(super) use menu::view;

/// The menu over a page: what a page's reader does with the text and the page is left of it.
#[cfg(target_os = "macos")]
mod menu {
    use flui_foundation::panic::{AfterPanic, os_entry};
    use objc2::rc::Retained;
    use objc2::runtime::NSObject;
    use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send};
    use objc2_app_kit::{
        NSEvent, NSMenu, NSResponder, NSUserInterfaceItemIdentification as _, NSView,
    };
    use objc2_web_kit::WKWebViewConfiguration;

    use super::super::is_a_text;
    use super::super::menu::{Entry, left};
    use super::super::view::WKWebView;

    define_class!(
        // SAFETY: the class is made to be a superclass, and this one adds no ivars.
        #[unsafe(super(WKWebView, NSView, NSResponder, NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "FLUIWebPageView"]
        #[ivars = ()]
        struct PageView;

        impl PageView {
            #[unsafe(method(willOpenMenu:withEvent:))]
            fn will_open_menu(&self, menu: &NSMenu, event: &NSEvent) {
                os_entry(
                    "willOpenMenu:withEvent:",
                    menu,
                    // No menu is shown but one that was gone through.
                    AfterPanic::Answer(NSMenu::removeAllItems),
                    || {
                        // SAFETY: the superclass's own method, with what AppKit handed this one.
                        let () = unsafe { msg_send![super(self), willOpenMenu: menu, withEvent: event] };
                        keep_only_reading(menu, is_a_text(&self.uri()));
                    },
                );
            }
        }
    );

    fn keep_only_reading(menu: &NSMenu, is_of_a_text: bool) {
        let items = menu.itemArray();
        let entries = items.iter().map(|item| {
            if item.isSeparatorItem() {
                return Entry::Separator;
            }
            let name = item.identifier();
            name.map_or_else(
                || Entry::Unnamed(item.tag()),
                |name| Entry::Named(name.to_string()),
            )
        });
        let stays = left(entries.collect(), is_of_a_text);
        for (item, stays) in items.iter().zip(stays) {
            if !stays {
                menu.removeItem(&item);
            }
        }
    }

    /// The view of a page, with nothing in it.
    pub(in super::super) fn view(
        main: MainThreadMarker,
        configuration: &WKWebViewConfiguration,
    ) -> Retained<WKWebView> {
        let this = PageView::alloc(main).set_ivars(());
        // SAFETY: the superclass's designated initializer, sent once to the instance just
        // allocated.
        let view: Retained<PageView> = unsafe {
            msg_send![super(this), initWithFrame: objc2_foundation::NSRect::ZERO, configuration: configuration]
        };
        let view = Retained::into_super(view);
        view.prepare();
        view
    }
}
