//! The application while its own loop runs (`MacOSPlatform::run`), as the
//! rest of the system talks to it: by the Apple Events the Dock's Quit, a
//! browser's link and the Finder's document send. Each case sends its process
//! the same event from the main queue.
//!
//! These are cases of `appkit_window`, whose harness gives them the main
//! thread. Each needs a process of its own, as nextest runs every case: a
//! loop's launch is the process's, and `application:openURLs:` counts as
//! reaching a running application only after `applicationDidFinishLaunching:`.
//! AppKit tells the delegate so after its loop has started, so the main queue
//! is served before it: an open sent from bootstrap through the main queue
//! arrives while the application is still launching, and is its launch. The
//! cases that open to a running application send their event from a turn the
//! launch's own notification queues ([`send_once_launched`]).

use std::cell::Cell;
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchTime};
use flui_native::testing::app::{AppCall, AppLog};
use flui_native::{
    AppHandler, MacOSPlatform, OwnerPlatform, Platform as _, QuitAnswer, WindowOpen,
};
use flui_platform::input::keyboard::{Key, Modifiers};
use flui_platform::menu::{
    BarPlace, MenuBarEvent, MenuBarMenus, MenuBarPicture, MenuCommand, MenuEntryId, MenuKey,
    MenuTable,
};
use flui_platform::{Launch, WindowCommand, WindowOptions};
use flui_testing::window_handler::{HandlerCall, RecordingWindowHandler};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{MainThreadMarker, class, msg_send};
use objc2_app_kit::{
    NSApplication, NSApplicationDidFinishLaunchingNotification, NSEvent, NSEventModifierFlags,
    NSEventType,
};
use objc2_foundation::{
    NSError, NSNotification, NSNotificationCenter, NSObjectProtocol, NSPoint, NSString, NSURL,
};

use super::cases;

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

/// Send the event from the turn of the main queue that
/// `NSApplicationDidFinishLaunchingNotification` queues, so it reaches an
/// application whose launch is over: the notification is the one AppKit tells
/// the delegate by (`applicationDidFinishLaunching:`), and the turn it queues
/// runs after every observer of it heard it, the delegate included. Sent from
/// bootstrap instead, the event arrives before it, as the launch.
///
/// The event is sent once; the observer stays until the returned value drops.
#[expect(
    unsafe_code,
    reason = "AppKit's notification name and Foundation's observer, bound for this function alone"
)]
fn send_once_launched(class: u32, id: u32, about: About) -> LaunchObserver {
    let about = Cell::new(Some(about));
    let block = RcBlock::new(move |_: NonNull<NSNotification>| {
        if let Some(about) = about.take() {
            send_from_the_loop(class, id, about);
        }
    });
    let center = NSNotificationCenter::defaultCenter();
    // SAFETY: the name is AppKit's immutable notification-name constant; a
    // `nil` object hears the notification from any sender and a `nil` queue
    // runs the block where AppKit posts it, the main thread; the observer is
    // removed when `LaunchObserver` drops.
    let token = unsafe {
        center.addObserverForName_object_queue_usingBlock(
            Some(NSApplicationDidFinishLaunchingNotification),
            None,
            None,
            &block,
        )
    };
    LaunchObserver { center, token }
}

/// The observer [`send_once_launched`] adds, removed as it drops.
struct LaunchObserver {
    center: Retained<NSNotificationCenter>,
    token: Retained<ProtocolObject<dyn NSObjectProtocol>>,
}

impl Drop for LaunchObserver {
    #[expect(unsafe_code, reason = "Foundation's observer removal")]
    fn drop(&mut self) {
        let token: &AnyObject = (*self.token).as_ref();
        // SAFETY: `token` is the observer `addObserverForName:` returned to
        // this centre.
        unsafe { self.center.removeObserver(token) };
    }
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

/// The host installs the standard menus as the loop starts and takes them away as
/// it ends (ADR-0535 §1), and Quit asks the application.
pub(super) fn the_standard_menus_are_there_while_the_loop_runs() {
    let main = MainThreadMarker::new().expect("the cases run on the main thread");
    let app = NSApplication::sharedApplication(main);
    let platform = MacOSPlatform::try_new().expect("the AppKit platform");
    let log = AppLog::new();
    let patience = Patience::default();
    let started = patience.clone();
    log.bootstrap(move |_| {
        DispatchQueue::main().exec_async(|| {
            let main = MainThreadMarker::new().expect("the main queue");
            let bar = NSApplication::sharedApplication(main).mainMenu();
            let bar = bar.expect("the host installs a menu bar");
            assert_eq!(bar.numberOfItems(), 6);
            let own = bar.itemAtIndex(0).and_then(|item| item.submenu());
            let own = own.expect("the application's own menu");
            let last = own.numberOfItems() - 1;
            let quit = own.itemAtIndex(last).expect("the menu's last entry");
            assert_eq!(quit.keyEquivalent().to_string(), "q");
            own.performActionForItemAtIndex(last);
        });
        started.start();
        Ok(())
    });
    let asked = patience.clone();
    log.answer_quit_with(move || {
        asked.heard();
        QuitAnswer::Quit
    });

    Box::new(platform)
        .run(Rc::clone(&log) as Rc<dyn AppHandler>)
        .expect("the loop ran");

    assert!(!patience.ran_out(), "Quit reached no one: {log:?}");
    assert!(app.mainMenu().is_none(), "the bar goes with the loop");
}

/// The entries of a window join the standard ones while it is the one in front, and
/// one of them is chosen by the pointer and by its key once, where the window says it
/// can be (ADR-0557 §7 to §11).
pub(super) fn the_bar_has_the_entries_of_the_window_in_front() {
    let main = MainThreadMarker::new().expect("the cases run on the main thread");
    // Not launched here: AppKit gives an application that launches without a bar one of its own,
    // which the host would keep.
    let app = NSApplication::sharedApplication(main);
    let platform = MacOSPlatform::try_new().expect("the AppKit platform");
    let log = AppLog::new();
    log.bootstrap(move |owner| {
        work_the_bar(&app, &owner);
        owner.quit();
        Ok(())
    });
    log.answer_quit_with(|| QuitAnswer::Quit);
    Box::new(platform)
        .run(Rc::clone(&log) as Rc<dyn AppHandler>)
        .expect("the loop ran");
}

fn work_the_bar(app: &NSApplication, owner: &OwnerPlatform) {
    let picture = |label: &'static str| {
        let key = MenuKey::new(Key::character("j"), Modifiers::META);
        let entry = MenuCommand::new(label, label).key(key).into();
        let menus = [(BarPlace::File, "File".into(), vec![entry])];
        let menus = MenuBarMenus::try_new(None, None, menus).expect("a well formed menu");
        MenuTable::new().draw_bar(&menus).expect("ids left")
    };
    let open = |picture: &MenuBarPicture| {
        let handler = RecordingWindowHandler::new();
        let opened = owner.open_window(WindowOptions::default(), Rc::clone(&handler) as _);
        let WindowOpen::Ready(window) = opened.expect("a window opens") else {
            panic!("a window opens at once in the bootstrap");
        };
        let menus = WindowCommand::MenuBar(Some(Box::new(picture.clone())));
        cases::command_to(&*window, menus);
        (window, handler)
    };
    let file = || {
        let bar = app.mainMenu().expect("the host installs a menu bar");
        let file = bar.itemAtIndex(1).and_then(|item| item.submenu());
        file.expect("the File menu")
    };
    let shows = |first: &str| {
        cases::run_until(|| {
            let entry = file().itemAtIndex(0);
            entry.is_some_and(|entry| entry.title().to_string() == first)
        })
    };
    let chosen = |handler: &RecordingWindowHandler| -> Vec<MenuEntryId> {
        let calls = handler.take_calls().into_iter();
        let events = calls.filter_map(|call| match call {
            HandlerCall::MenuBar(MenuBarEvent::Chosen(id)) => Some(id),
            _ => None,
        });
        events.collect()
    };
    let (save, export) = (picture("Save"), picture("Export"));
    let [saves, exports] = [&save, &export].map(|bar| bar.menus[0].menu.entries()[0].id);
    let (first, first_heard) = open(&save);
    let (second, second_heard) = open(&export);
    let key = || {
        let letter = NSString::from_str("j");
        let key = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
            NSEventType::KeyDown,
            NSPoint::new(0.0, 0.0),
            NSEventModifierFlags::Command,
            0.0,
            cases::ns_window_of(&*first).windowNumber(),
            None,
            &letter,
            &letter,
            false,
            0x26,
        );
        key.expect("AppKit makes a key event")
    };
    let press = || {
        let bar = app.mainMenu().expect("the host installs a menu bar");
        bar.performKeyEquivalent(&key())
    };

    cases::key_window_notice(&cases::ns_window_of(&*second), true);
    assert!(shows("Export"), "the second window is in front");
    cases::key_window_notice(&cases::ns_window_of(&*first), true);
    assert!(shows("Save"), "the first one is");
    assert_eq!(file().numberOfItems(), 3, "a line, and the standard Close");

    // The entry is off until the window says it can be chosen.
    let _ = press();
    assert_eq!(chosen(&first_heard), []);
    first_heard.react_to_menu_entry(move |id| id == saves);
    second_heard.react_to_menu_entry(move |id| id == exports);
    file().update();
    let entry = file().itemAtIndex(0).expect("the entry");
    assert!(entry.isEnabled());
    file().performActionForItemAtIndex(0);
    assert!(press(), "the key belongs to the entry");
    assert_eq!(chosen(&first_heard), [saves, saves]);
    assert_eq!(chosen(&second_heard), []);

    // The key by way of the window: its content hears it, and leaves it on purpose.
    let window = cases::ns_window_of(&*first);
    let view = cases::ns_view_of(&*first);
    assert!(window.makeFirstResponder(Some(&view)));
    view.performKeyEquivalent(&key());
    assert_eq!(chosen(&first_heard), []);

    // Another window is in front already, and the entries are the first one's until
    // the loop draws the bar anew.
    cases::key_window_notice(&cases::ns_window_of(&*second), true);
    file().performActionForItemAtIndex(0);
    assert_eq!(chosen(&first_heard), [saves]);
    cases::key_window_notice(&cases::ns_window_of(&*first), true);

    // The bar is empty of them once the window closed, and the other one's as it
    // comes to the front.
    cases::command_to(&*first, WindowCommand::Close);
    cases::key_window_notice(&cases::ns_window_of(&*second), true);
    assert!(shows("Export"));
    cases::command_to(&*second, WindowCommand::Close);
    assert!(shows("Close"), "the standard menus alone");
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

/// Run an application that `about` is opened in by the event `id` of `class`
/// once its launch is over, until it hears of it.
fn opened_while_running(class: u32, id: u32, about: About) -> Rc<AppLog> {
    let platform = MacOSPlatform::try_new().expect("the AppKit platform");
    let log = AppLog::new();
    let patience = Patience::default();
    let started = patience.clone();
    let waited = patience.clone();
    let launched = send_once_launched(class, id, about);
    log.bootstrap(move |_| {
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
    drop(launched);
    assert!(!waited.ran_out(), "the open reached no one: {log:?}");
    log
}

/// A link another application opens reaches the running application whole.
pub(super) fn a_link_reaches_the_running_application() {
    const LINK: &str = "flui-case://orders/42?tab=notes%20and%20files#last";

    let log = opened_while_running(GET_URL, GET_URL, About::Link(LINK));
    let opens = log.opens();
    let [opened_items] = opens.as_slice() else {
        panic!("one link was opened: {log:?}");
    };
    assert_eq!(opened_items.urls, [LINK]);
    assert!(opened_items.files.is_empty(), "{opened_items:?}");
    assert_eq!(opened_items.launch, Launch::Running);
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
    let [opened_items] = opens.as_slice() else {
        panic!("one document was opened: {log:?}");
    };
    assert!(opened_items.urls.is_empty(), "{opened_items:?}");
    let [file] = opened_items.files.as_slice() else {
        panic!("one document was opened: {opened_items:?}");
    };
    assert_eq!(
        std::fs::read_to_string(&file.path).expect("the document opens at its path"),
        "kept"
    );
    assert_eq!(opened_items.launch, Launch::Running);
}
