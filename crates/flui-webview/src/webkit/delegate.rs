//! What `WebKit` asks of a page and tells of it, by one object that hears it all.
//!
//! Each method is found by its selector, and refuses where the page is gone or its answer fails.

use std::ffi::c_void;
use std::rc::Weak;

use block2::DynBlock;
use flui_foundation::panic::{AfterPanic, ContainedIvars, os_entry};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass as _, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_foundation::{
    NSError, NSString, NSURLAuthenticationChallenge, NSURLAuthenticationMethodServerTrust,
    NSURLCredential, NSURLSessionAuthChallengeDisposition as Disposition,
};
use objc2_web_kit::{
    WKNavigation, WKNavigationAction, WKNavigationActionPolicy, WKNavigationResponse,
    WKNavigationResponsePolicy, WKPermissionDecision, WKScriptMessage, WKScriptMessageHandler,
    WKUserContentController,
};

use super::Page;

/// The page may go there, in this view. The plain word for it hands a pressed link of a site that
/// another application is of to that application (`_WKNavigationActionPolicyAllowWithoutTryingAppLink`).
const ALLOW_HERE: WKNavigationActionPolicy =
    WKNavigationActionPolicy(WKNavigationActionPolicy::Allow.0 + 2);

type Decide<T> = DynBlock<dyn Fn(T)>;
type Trust = DynBlock<dyn Fn(Disposition, *mut NSURLCredential)>;

define_class!(
    // SAFETY: `NSObject` has no subclassing requirements.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "FLUIWebPageDelegate"]
    #[ivars = ContainedIvars<Weak<Page>>]
    pub(super) struct Delegate;

    // SAFETY: `NSObjectProtocol` has no requirements of its own.
    unsafe impl NSObjectProtocol for Delegate {}

    // SAFETY: the method is of the protocol's signature.
    unsafe impl WKScriptMessageHandler for Delegate {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn did_receive_script_message(&self, _: &WKUserContentController, said: &WKScriptMessage) {
            self.told("didReceiveScriptMessage:", |page| page.on_script_message(said));
        }
    }

    /// `WKNavigationDelegate`, whose methods the bindings have for macOS alone.
    impl Delegate {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn may_go(
            &self,
            _: &AnyObject,
            action: &WKNavigationAction,
            decide: &Decide<WKNavigationActionPolicy>,
        ) {
            os_entry(
                "decidePolicyForNavigationAction:",
                decide,
                AfterPanic::Answer(|decide: &Decide<WKNavigationActionPolicy>| {
                    decide.call((WKNavigationActionPolicy::Cancel,));
                }),
                || {
                    let may_go = self.ivars().upgrade().is_some_and(|page| page.may_act(action));
                    decide.call((if may_go {
                        ALLOW_HERE
                    } else {
                        WKNavigationActionPolicy::Cancel
                    },));
                },
            );
        }

        #[unsafe(method(webView:decidePolicyForNavigationResponse:decisionHandler:))]
        fn may_come(
            &self,
            _: &AnyObject,
            response: &WKNavigationResponse,
            decide: &Decide<WKNavigationResponsePolicy>,
        ) {
            os_entry(
                "decidePolicyForNavigationResponse:",
                decide,
                AfterPanic::Answer(|decide: &Decide<WKNavigationResponsePolicy>| {
                    decide.call((WKNavigationResponsePolicy::Cancel,));
                }),
                || {
                    decide.call((if super::is_a_page(response) {
                        WKNavigationResponsePolicy::Allow
                    } else {
                        WKNavigationResponsePolicy::Cancel
                    },));
                },
            );
        }

        #[unsafe(method(webView:didStartProvisionalNavigation:))]
        fn did_start_provisional_navigation(
            &self,
            _: &AnyObject,
            navigation: Option<&WKNavigation>,
        ) {
            self.told("didStartProvisionalNavigation:", |page| {
                page.on_navigation_started(navigation);
            });
        }

        #[unsafe(method(webView:didReceiveServerRedirectForProvisionalNavigation:))]
        fn did_receive_server_redirect(&self, _: &AnyObject, navigation: Option<&WKNavigation>) {
            self.told("didReceiveServerRedirectForProvisionalNavigation:", |page| {
                page.on_navigation_redirected(navigation);
            });
        }

        #[unsafe(method(webView:didCommitNavigation:))]
        fn did_commit_navigation(&self, _: &AnyObject, navigation: Option<&WKNavigation>) {
            self.told("didCommitNavigation:", |page| page.on_navigation_committed(navigation));
        }

        #[unsafe(method(webView:didFinishNavigation:))]
        fn did_finish_navigation(&self, _: &AnyObject, navigation: Option<&WKNavigation>) {
            self.told("didFinishNavigation:", |page| page.on_navigation_finished(navigation));
        }

        #[unsafe(method(webView:didFailNavigation:withError:))]
        fn did_fail_navigation(
            &self,
            _: &AnyObject,
            navigation: Option<&WKNavigation>,
            error: &NSError,
        ) {
            self.told("didFailNavigation:", |page| page.on_navigation_failed(navigation, error));
        }

        #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
        fn did_fail_provisional_navigation(
            &self,
            _: &AnyObject,
            navigation: Option<&WKNavigation>,
            error: &NSError,
        ) {
            self.told("didFailProvisionalNavigation:", |page| {
                page.on_navigation_failed(navigation, error);
            });
        }

        /// A server's certificate is judged by the system, and a name or a certificate of the
        /// user's is not given.
        #[unsafe(method(webView:didReceiveAuthenticationChallenge:completionHandler:))]
        fn did_receive_authentication_challenge(
            &self,
            _: &AnyObject,
            challenge: &NSURLAuthenticationChallenge,
            answer: &Trust,
        ) {
            os_entry(
                "didReceiveAuthenticationChallenge:",
                answer,
                AfterPanic::Answer(|answer: &Trust| {
                    let cancel = Disposition::CancelAuthenticationChallenge;
                    answer.call((cancel, std::ptr::null_mut()));
                }),
                || {
                    let space = challenge.protectionSpace();
                    let method = space.authenticationMethod();
                    // SAFETY: a constant of the framework's.
                    let is_the_servers = *method == *unsafe { NSURLAuthenticationMethodServerTrust };
                    let disposition = if is_the_servers || space.isProxy() {
                        Disposition::PerformDefaultHandling
                    } else {
                        Disposition::RejectProtectionSpace
                    };
                    answer.call((disposition, std::ptr::null_mut()));
                },
            );
        }

        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn web_content_process_did_terminate(&self, _: &AnyObject) {
            self.told("webViewWebContentProcessDidTerminate:", Page::on_process_ended);
        }
    }

    /// `WKUIDelegate`. A script's dialog nobody shows is dismissed, and so is a page's question
    /// whether it may be left and, on macOS, a field that asks for a file.
    impl Delegate {
        /// No window: the page goes there itself, or does not.
        #[unsafe(method(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
        fn create_web_view(
            &self,
            _: &AnyObject,
            _: &AnyObject,
            action: &WKNavigationAction,
            _: &AnyObject,
        ) -> *mut AnyObject {
            self.told("createWebViewWithConfiguration:", |page| page.window(action));
            std::ptr::null_mut()
        }

        /// A finger held on a link, where the page's style lets it through (`before_the_page.js`):
        /// the application has no menu for it.
        #[cfg(target_os = "ios")]
        #[unsafe(method(webView:contextMenuConfigurationForElement:completionHandler:))]
        fn context_menu_configuration(
            &self,
            _: &AnyObject,
            _: &AnyObject,
            decide: &Decide<*mut AnyObject>,
        ) {
            os_entry(
                "contextMenuConfigurationForElement:",
                decide,
                AfterPanic::Answer(|_: &Decide<*mut AnyObject>| ()),
                || decide.call((std::ptr::null_mut(),)),
            );
        }

        #[unsafe(method(webView:requestMediaCapturePermissionForOrigin:initiatedByFrame:type:decisionHandler:))]
        fn request_media_capture_permission(
            &self,
            _: &AnyObject,
            _: &AnyObject,
            _: &AnyObject,
            _: isize,
            decide: &Decide<WKPermissionDecision>,
        ) {
            deny("requestMediaCapturePermissionForOrigin:", decide);
        }

        #[unsafe(method(webView:requestDeviceOrientationAndMotionPermissionForOrigin:initiatedByFrame:decisionHandler:))]
        fn request_motion_permission(
            &self,
            _: &AnyObject,
            _: &AnyObject,
            _: &AnyObject,
            decide: &Decide<WKPermissionDecision>,
        ) {
            deny("requestDeviceOrientationAndMotionPermissionForOrigin:", decide);
        }

        /// From macOS 27 and iOS 27: before them a script of the engine's answers the page.
        #[unsafe(method(webView:requestGeolocationPermissionForOrigin:initiatedByFrame:decisionHandler:))]
        fn request_geolocation_permission(
            &self,
            _: &AnyObject,
            _: &AnyObject,
            _: &AnyObject,
            decide: &Decide<WKPermissionDecision>,
        ) {
            deny("requestGeolocationPermissionForOrigin:", decide);
        }
    }

    impl Delegate {
        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn observe_value(
            &self,
            _: Option<&NSString>,
            _: Option<&AnyObject>,
            _: Option<&AnyObject>,
            _: *mut c_void,
        ) {
            self.told("observeValueForKeyPath:", Page::tell_facts);
        }
    }
);

fn deny(entry: &'static str, decide: &Decide<WKPermissionDecision>) {
    os_entry(
        entry,
        decide,
        AfterPanic::Answer(|_: &Decide<WKPermissionDecision>| ()),
        || decide.call((WKPermissionDecision::Deny,)),
    );
}

impl Delegate {
    pub(super) fn new(main: MainThreadMarker, page: Weak<Page>) -> Retained<Self> {
        let this = Self::alloc(main).set_ivars(ContainedIvars::new(page));
        // SAFETY: `NSObject`'s `init`, on an instance whose ivars are set.
        unsafe { msg_send![super(this), init] }
    }

    pub(super) fn page(&self) -> &Weak<Page> {
        self.ivars()
    }

    pub(super) fn as_handler(&self) -> &ProtocolObject<dyn WKScriptMessageHandler> {
        ProtocolObject::from_ref(self)
    }

    /// Hands the page something `WebKit` tells and asks nothing by.
    fn told(&self, entry: &'static str, tell: impl FnOnce(&Page)) {
        os_entry(entry, (), AfterPanic::Answer(|()| ()), || {
            if let Some(page) = self.ivars().upgrade() {
                tell(&page);
            }
        });
    }
}
