//! The application while its own loop runs (`MacOSPlatform::run`), as the
//! rest of the system talks to it: by the Apple Events the Dock's Quit, a
//! browser's link and the Finder's document send. Each case sends its process
//! the same event from the main queue.
//!
//! These are cases of `appkit_window`, whose harness gives them the main
//! thread. They come first in its list: `application:openURLs:` counts as
//! reaching a running application only after AppKit's launch finished inside
//! the loop, and the other cases finish the launch by hand.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use flui_native::testing::app::{AppCall, AppLog};
use flui_native::{AppHandler, MacOSPlatform, Platform as _, QuitAnswer};
use flui_platform::Launch;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, class, msg_send};
use objc2_app_kit::NSApplication;
use objc2_foundation::{NSError, NSString, NSURL};

/// `kCoreEventClass`, the class of the events every application answers.
const CORE_EVENT: u32 = u32::from_be_bytes(*b"aevt");
/// `kAEQuitApplication`.
const QUIT: u32 = u32::from_be_bytes(*b"quit");
/// `kAEOpenDocuments`.
const OPEN_DOCUMENTS: u32 = u32::from_be_bytes(*b"odoc");
/// `kInternetEventClass` and `kAEGetURL`, which share their code.
const GET_URL: u32 = u32::from_be_bytes(*b"GURL");
/// `keyDirectObject`, the parameter that says what an event is about.
const DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");
/// How long an event has to reach the application.
const ANSWER_WITHIN: Duration = Duration::from_secs(20);

/// What an event is about.
enum About {
    Nothing,
    Link(&'static str),
    Document(String),
}

/// Send this process the event `id` of `class`, as another application does.
#[expect(
    unsafe_code,
    reason = "Foundation's Apple Event descriptors, bound for this file alone"
)]
fn send_to_this_process(class: u32, id: u32, about: &About) {
    let descriptors = class!(NSAppleEventDescriptor);
    // SAFETY: each selector is sent to the class or to an instance it
    // returned, with the argument and return types Foundation's header
    // declares; `-1` is `kAutoGenerateReturnID`, `0` is
    // `kAnyTransactionID`, `1` is `NSAppleEventSendNoReply` and a timeout of
    // `-1` is the default one.
    let sent: Result<Retained<AnyObject>, Retained<NSError>> = unsafe {
        let target: Retained<AnyObject> = msg_send![descriptors, currentProcessDescriptor];
        let event: Retained<AnyObject> = msg_send![
            descriptors,
            appleEventWithEventClass: class,
            eventID: id,
            targetDescriptor: &*target,
            returnID: -1_i16,
            transactionID: 0_i32,
        ];
        let object: Option<Retained<AnyObject>> = match about {
            About::Nothing => None,
            About::Link(link) => {
                msg_send![descriptors, descriptorWithString: &*NSString::from_str(link)]
            }
            About::Document(path) => {
                let url = NSURL::fileURLWithPath(&NSString::from_str(path));
                msg_send![descriptors, descriptorWithFileURL: &*url]
            }
        };
        if let Some(object) = object {
            let () = msg_send![&event, setParamDescriptor: &*object, forKeyword: DIRECT_OBJECT];
        }
        msg_send![&event, sendEventWithOptions: 1_usize, timeout: -1.0_f64, error: _]
    };
    // The answer is told, not judged: a document's event sent within one process answers that it
    // timed out (-1712), at once, though the application is handed the document. What reached the
    // application is the case's assertion.
    if let Err(error) = sent {
        eprintln!("the event's send answered: {error}");
    }
}

/// Send the event from a turn of the main queue, which the loop serves once
/// it runs.
fn send_from_the_loop(class: u32, id: u32, about: About) {
    DispatchQueue::main().exec_async(move || send_to_this_process(class, id, &about));
}

/// A case's time to hear its event. An event that reached no one asks the
/// loop to end, so that the case fails by its assertion.
#[derive(Clone, Default)]
struct Patience {
    heard: Arc<AtomicBool>,
    ran_out: Arc<AtomicBool>,
}

impl Patience {
    /// Count [`ANSWER_WITHIN`] on the loop that is about to run.
    fn start(&self) {
        let ends = DispatchTime::try_from(ANSWER_WITHIN).expect("a time the queue can wait for");
        let patience = self.clone();
        DispatchQueue::main()
            .after(ends, move || {
                if !patience.heard.load(Ordering::Relaxed)
                    && let Some(main) = MainThreadMarker::new()
                {
                    patience.ran_out.store(true, Ordering::Relaxed);
                    NSApplication::sharedApplication(main).terminate(None);
                }
            })
            .expect("the main queue takes work");
    }

    fn heard(&self) {
        self.heard.store(true, Ordering::Relaxed);
    }

    fn ran_out(&self) -> bool {
        self.ran_out.load(Ordering::Relaxed)
    }
}

/// The Dock's Quit asks the application and does not end it: an application
/// that keeps running (a window holds unsaved work) goes on, and hears the
/// next one, whose consent ends the loop.
pub(super) fn a_quit_is_asked_of_the_application_and_ends_the_loop_on_its_consent() {
    let platform = MacOSPlatform::try_new().expect("the AppKit platform");
    let log = AppLog::new();
    let refused = Rc::new(Cell::new(false));
    let patience = Patience::default();
    let started = patience.clone();
    log.bootstrap(move |_| {
        send_from_the_loop(CORE_EVENT, QUIT, About::Nothing);
        started.start();
        Ok(())
    });
    let asked = patience.clone();
    log.answer_quit_with(move || {
        if refused.replace(true) || asked.ran_out() {
            asked.heard();
            QuitAnswer::Quit
        } else {
            send_from_the_loop(CORE_EVENT, QUIT, About::Nothing);
            QuitAnswer::KeepRunning
        }
    });

    Box::new(platform)
        .run(Rc::clone(&log) as Rc<dyn AppHandler>)
        .expect("the loop ran");

    assert!(!patience.ran_out(), "a quit reached no one: {log:?}");
    let quits: Vec<AppCall> = log
        .calls()
        .into_iter()
        .filter(|call| matches!(call, AppCall::QuitAsked | AppCall::Quit))
        .collect();
    assert_eq!(
        quits,
        [AppCall::QuitAsked, AppCall::QuitAsked, AppCall::Quit],
        "asked, refused, asked again, granted: {log:?}"
    );
}

/// Run an application that `about` is opened in by the event `id` of `class`,
/// until it hears of it.
fn opened_while_running(class: u32, id: u32, about: About) -> Rc<AppLog> {
    let platform = MacOSPlatform::try_new().expect("the AppKit platform");
    let log = AppLog::new();
    let patience = Patience::default();
    let started = patience.clone();
    log.bootstrap(move |_| {
        send_from_the_loop(class, id, about);
        started.start();
        Ok(())
    });
    log.react(move |call, owner| {
        if matches!(call, AppCall::Opened { .. }) {
            patience.heard();
            owner.quit();
        }
    });

    Box::new(platform)
        .run(Rc::clone(&log) as Rc<dyn AppHandler>)
        .expect("the loop ran");
    log
}

/// A link another application opens reaches the running application whole.
pub(super) fn a_link_reaches_the_running_application() {
    const LINK: &str = "flui-case://orders/42?tab=notes%20and%20files#last";

    let log = opened_while_running(GET_URL, GET_URL, About::Link(LINK));
    let opens = log.opens();
    let [opened] = opens.as_slice() else {
        panic!("one link was opened: {log:?}");
    };
    assert_eq!(opened.urls, [LINK]);
    assert!(opened.files.is_empty(), "{opened:?}");
    assert_eq!(opened.launch, Launch::Running);
}

/// A document opened from the Finder reaches the running application as its
/// file, not as a link.
pub(super) fn a_document_reaches_the_running_application() {
    let folder = tempfile::tempdir().expect("a folder for the document");
    let document = folder.path().join("a note.txt");
    std::fs::write(&document, "kept").expect("the document");
    let path = document.to_str().expect("a path in UTF-8").to_owned();

    let log = opened_while_running(CORE_EVENT, OPEN_DOCUMENTS, About::Document(path));
    let opens = log.opens();
    let [opened] = opens.as_slice() else {
        panic!("one document was opened: {log:?}");
    };
    assert!(opened.urls.is_empty(), "{opened:?}");
    let [file] = opened.files.as_slice() else {
        panic!("one document was opened: {opened:?}");
    };
    assert_eq!(
        std::fs::read_to_string(&file.path).expect("the document opens at its path"),
        "kept"
    );
    assert_eq!(opened.launch, Launch::Running);
}
