//! Browser adapter contracts against a controlled JS native-API boundary.
//! Runs on Node in the existing wasm lane; it does not change OS preferences.
#![cfg(target_arch = "wasm32")]

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use flui_native::{Platform, WebPlatform};
use flui_platform::MotionPreference;
use wasm_bindgen::prelude::*;
use wasm_bindgen_test::wasm_bindgen_test;

use flui_native::testing::app;
#[path = "wasm32/display.rs"]
mod display;
#[path = "wasm32/history_back.rs"]
mod history_back;
#[path = "wasm32/page_address.rs"]
mod page_address;
#[path = "wasm32/page_export.rs"]
mod page_export;
#[path = "wasm32/page_store.rs"]
mod page_store;
#[path = "wasm32/wake_deadline.rs"]
mod wake_deadline;
#[path = "wasm32/web_page_lifecycle.rs"]
mod web_page_lifecycle;

#[wasm_bindgen(inline_js = r#"
let restore;
let reduced = false;
let motionSupported = true;
// 'more', 'less', 'no-preference', 'custom', or null when unsupported.
let contrast = 'no-preference';
// true, false, or null when unsupported.
let forced = false;
let languages = ['en-US'];
let language = 'en-US';
let queries = [];
let windowEvents;
let windowListeners;
let registrationFails = false;
let removalFails = false;
// How many times the browser was asked for an observation.
let questions = 0;

function matchesQuery(query) {
    switch (query) {
        case '(prefers-reduced-motion: reduce)': return motionSupported && reduced;
        case '(prefers-reduced-motion: no-preference)': return motionSupported && !reduced;
        case '(prefers-contrast: more)': return contrast === 'more';
        case '(prefers-contrast: less)': return contrast === 'less';
        case '(prefers-contrast: no-preference)': return contrast === 'no-preference';
        case '(forced-colors: active)': return forced === true;
        case '(forced-colors: none)': return forced === false;
        default: throw new Error(`unexpected media query ${query}`);
    }
}
// Count the listeners a target really holds for the `observed` events; refuse
// on demand.
function guard(target, listeners, ...observed) {
    const add = target.addEventListener.bind(target);
    const remove = target.removeEventListener.bind(target);
    target.addEventListener = (name, callback) => {
        if (observed.includes(name)) {
            if (registrationFails) throw new Error('registration refused');
            listeners.add(callback);
        }
        add(name, callback);
    };
    target.removeEventListener = (name, callback) => {
        if (observed.includes(name)) {
            if (removalFails) throw new Error('removal refused');
            listeners.delete(callback);
        }
        remove(name, callback);
    };
}
export function installPreferenceProbe() {
    const previous = Object.getPrototypeOf(globalThis);
    const names = ['Window', 'matchMedia', 'requestAnimationFrame', 'navigator'];
    const descriptors = names.map(name => Object.getOwnPropertyDescriptor(globalThis, name));
    class ProbeWindow {}
    windowEvents = new EventTarget();
    windowListeners = new Set();
    guard(windowEvents, windowListeners, 'languagechange', 'focus');
    ProbeWindow.prototype.addEventListener = (name, callback) => windowEvents.addEventListener(name, callback);
    ProbeWindow.prototype.removeEventListener = (name, callback) => windowEvents.removeEventListener(name, callback);
    globalThis.Window = ProbeWindow;
    Object.setPrototypeOf(globalThis, ProbeWindow.prototype);
    reduced = false;
    motionSupported = true;
    contrast = 'no-preference';
    forced = false;
    languages = ['en-US'];
    language = 'en-US';
    queries = [];
    registrationFails = false;
    removalFails = false;
    Object.defineProperty(globalThis, 'navigator', {
        configurable: true,
        get: () => { questions += 1; return { languages, language }; },
    });
    globalThis.matchMedia = query => {
        matchesQuery(query);
        const target = new EventTarget();
        const listeners = new Set();
        guard(target, listeners, 'change');
        Object.defineProperty(target, 'matches', {
            get: () => { questions += 1; return matchesQuery(query); },
        });
        target.listenerCount = () => listeners.size;
        queries.push(target);
        return target;
    };
    globalThis.requestAnimationFrame = () => 1;
    restore = () => {
        Object.setPrototypeOf(globalThis, previous);
        names.forEach((name, index) => {
            if (descriptors[index]) Object.defineProperty(globalThis, name, descriptors[index]);
            else delete globalThis[name];
        });
    };
}
function changeQueries() {
    for (const query of queries) query.dispatchEvent(new Event('change'));
}
export function setReducedMotion(value) { reduced = value; changeQueries(); }
export function setContrast(value, forcedColors) { contrast = value; forced = forcedColors; changeQueries(); }
export function setLanguages(list, fallback) {
    languages = list;
    language = fallback;
    windowEvents.dispatchEvent(new Event('languagechange'));
}
export function focusWindow() { windowEvents.dispatchEvent(new Event('focus')); }
export function preferenceQuestions() { return questions; }
export function preferenceListenerCount() {
    return queries.reduce((sum, query) => sum + query.listenerCount(), 0) + windowListeners.size;
}
export function restorePreferenceProbe() { restore(); }
export function refusePreferenceRegistration(value) { registrationFails = value; }
export function refusePreferenceRemoval(value) { removalFails = value; }
export function supportMotion(value) { motionSupported = value; }
export function nextOwnerTask() { return new Promise(resolve => setImmediate(resolve)); }
"#)]
extern "C" {
    #[wasm_bindgen(js_name = installPreferenceProbe)]
    fn install_probe();
    #[wasm_bindgen(js_name = setReducedMotion)]
    fn set_reduced(value: bool);
    #[wasm_bindgen(js_name = setContrast)]
    fn set_contrast(value: JsValue, forced_colors: JsValue);
    #[wasm_bindgen(js_name = setLanguages)]
    fn set_languages(list: Vec<String>, fallback: JsValue);
    #[wasm_bindgen(js_name = preferenceListenerCount)]
    fn listener_count() -> usize;
    #[wasm_bindgen(js_name = focusWindow)]
    fn focus_window();
    #[wasm_bindgen(js_name = preferenceQuestions)]
    fn questions() -> usize;
    #[wasm_bindgen(js_name = restorePreferenceProbe)]
    fn restore_probe();
    #[wasm_bindgen(js_name = nextOwnerTask)]
    fn next_task() -> js_sys::Promise;
    #[wasm_bindgen(js_name = refusePreferenceRegistration)]
    fn refuse_registration(value: bool);
    #[wasm_bindgen(js_name = refusePreferenceRemoval)]
    fn refuse_removal(value: bool);
    #[wasm_bindgen(js_name = supportMotion)]
    fn support_motion(value: bool);
}

/// Every query and the window's `languagechange` and `focus` hold one listener
/// each.
const LISTENERS: usize = 9;

struct Probe;
impl Drop for Probe {
    fn drop(&mut self) {
        restore_probe();
    }
}

#[wasm_bindgen_test]
async fn browser_motion_observations_wake_replace_and_retire_their_owner() {
    install_probe();
    let _probe = Probe;
    support_motion(false);
    {
        let unsupported = WebPlatform::try_new().expect("unsupported query source");
        assert!(
            unsupported
                .preferences()
                .expect("unknown observation")
                .motion()
                .is_none(),
            "an unmatched unsupported query is not NoPreference"
        );
    }
    assert_eq!(listener_count(), 0);
    support_motion(true);
    refuse_registration(true);
    assert!(
        WebPlatform::try_new().is_err(),
        "failed registration is not an observation"
    );
    assert_eq!(listener_count(), 0);
    refuse_registration(false);
    let platform = WebPlatform::try_new().expect("browser source");
    assert_eq!(
        platform
            .preferences()
            .expect("initial observation")
            .motion(),
        Some(MotionPreference::NoPreference)
    );
    let owner = Rc::new(RefCell::new(None));
    let installed = Rc::clone(&owner);
    let wakes = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&wakes);
    Box::new(platform)
        .run(crate::app::on_ready(move |capability| {
            let proxy = capability.proxy();
            capability.on_wake(Box::new(move || {
                if observed.fetch_add(1, Ordering::SeqCst) == 0 {
                    proxy.wake().expect("reentrant next turn");
                }
            }));
            installed.replace(Some(capability));
            Ok(())
        }))
        .expect("browser loop");
    assert_eq!(listener_count(), LISTENERS);
    next_task().await.expect("the turn a new owner has");
    assert_eq!(
        wakes.load(Ordering::SeqCst),
        2,
        "reentry is delivered on another turn"
    );
    set_reduced(true);
    assert_eq!(
        wakes.load(Ordering::SeqCst),
        2,
        "DOM invalidation cannot run owner code inline"
    );
    next_task().await.expect("owner task");
    assert_eq!(wakes.load(Ordering::SeqCst), 3, "the change is a turn");
    assert_eq!(
        owner
            .borrow()
            .as_ref()
            .expect("owner")
            .preferences()
            .expect("changed observation")
            .motion(),
        Some(MotionPreference::Reduce)
    );
    let replacement = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&replacement);
    owner
        .borrow()
        .as_ref()
        .expect("owner")
        .on_wake(Box::new(move || {
            observed.fetch_add(1, Ordering::SeqCst);
        }));
    set_reduced(false);
    next_task().await.expect("replacement task");
    assert_eq!(replacement.load(Ordering::SeqCst), 1);
    assert_eq!(
        wakes.load(Ordering::SeqCst),
        3,
        "outgoing hook stays retired"
    );
    owner
        .borrow()
        .as_ref()
        .expect("owner")
        .proxy()
        .request_quit()
        .expect("quit");
    set_reduced(true);
    next_task().await.expect("quit task");
    assert_eq!(listener_count(), 0, "quit removes the native listener");
    assert!(
        owner
            .borrow()
            .as_ref()
            .expect("owner")
            .preferences()
            .is_err()
    );
    set_reduced(false);
    next_task().await.expect("late task");
    assert_eq!(
        replacement.load(Ordering::SeqCst),
        1,
        "late invalidation is inert"
    );

    let (retiring, retiring_wakes) = counter_owner();
    refuse_removal(true);
    retiring
        .proxy()
        .request_quit()
        .expect("quit with refused removal");
    next_task().await.expect("retirement task");
    assert_eq!(
        listener_count(),
        LISTENERS,
        "refused removal retains a valid trampoline"
    );
    set_reduced(true);
    next_task().await.expect("retained callback task");
    assert_eq!(
        retiring_wakes.load(Ordering::SeqCst),
        0,
        "retained callback is inert"
    );
    assert!(retiring.preferences().is_err());
    refuse_removal(false);
    let (successor, successor_wakes) = counter_owner();
    next_task().await.expect("the turn a new owner has");
    assert_eq!(successor_wakes.load(Ordering::SeqCst), 1);
    set_reduced(false);
    next_task().await.expect("successor task");
    assert_eq!(successor_wakes.load(Ordering::SeqCst), 2);
    assert_eq!(
        retiring_wakes.load(Ordering::SeqCst),
        0,
        "old source cannot reach successor"
    );
    successor.proxy().request_quit().expect("successor quit");
    next_task().await.expect("successor retirement");
    assert_eq!(
        listener_count(),
        LISTENERS,
        "only the inert refused removal remains"
    );
}

/// An owner whose turn reads the preferences, as an application's does, asks
/// the browser only after one of its events: turns for other work ask nothing,
/// and one event asks each question once. The reader's return to the page is
/// such an event, since a change of the regional formats sends none.
#[wasm_bindgen_test]
async fn a_turn_asks_the_browser_only_after_an_event() {
    install_probe();
    let _probe = Probe;
    let owner = Rc::new(RefCell::new(None::<flui_native::OwnerPlatform>));
    let installed = Rc::clone(&owner);
    let turns = Rc::new(RefCell::new(Vec::new()));
    let turn = Rc::clone(&turns);

    Box::new(WebPlatform::try_new().expect("browser source"))
        .run(crate::app::on_ready(move |capability| {
            let reader = Rc::clone(&installed);
            capability.on_wake(Box::new(move || {
                let reader = reader.borrow();
                let reader = reader.as_ref().expect("the owner is installed");
                let values = reader.preferences().expect("observation");
                reader.preferences_delivered(&values);
                turn.borrow_mut().push(values.motion());
            }));
            let first = capability.preferences().expect("first observation");
            capability.preferences_delivered(&first);
            installed.replace(Some(capability));
            Ok(())
        }))
        .expect("browser loop");
    next_task().await.expect("the start's turns");

    let proxy = owner.borrow().as_ref().expect("owner").proxy();

    turns.borrow_mut().clear();
    let asked = questions();
    // Each media query, and the navigator for its languages.
    let one_read = 7 + 1;
    for _ in 0..10 {
        proxy.wake().expect("a turn for other work");
        next_task().await.expect("owner task");
    }
    assert_eq!(turns.borrow().len(), 10, "the turns ran and read");
    assert_eq!(questions(), asked, "a turn with nothing said asked");

    set_reduced(true);
    next_task().await.expect("owner task");
    assert_eq!(
        turns.borrow().last(),
        Some(&Some(MotionPreference::Reduce)),
        "the change reached the turn"
    );
    assert_eq!(turns.borrow().len(), 11, "one turn for the change");
    assert_eq!(questions() - asked, one_read, "one read for seven events");

    focus_window();
    next_task().await.expect("owner task");
    assert_eq!(
        questions() - asked,
        2 * one_read,
        "the reader came back: one read"
    );

    proxy.request_quit().expect("quit");
    next_task().await.expect("quit task");
}

/// Contrast and the preferred languages are read again when they change, from
/// the media queries and `navigator.languages`; a feature the browser lacks
/// stays unobserved, and retirement removes the window's listener too.
#[wasm_bindgen_test]
async fn browser_contrast_and_languages_reach_their_owner() {
    use flui_platform::{Locale, SystemPreferences};

    install_probe();
    let _probe = Probe;
    let locales = |preferences: &SystemPreferences| {
        preferences.locales().map(|locales| {
            locales
                .iter()
                .map(Locale::to_language_tag)
                .collect::<Vec<_>>()
        })
    };
    set_contrast(JsValue::NULL, JsValue::NULL);
    set_languages(Vec::new(), JsValue::UNDEFINED);
    {
        let unknown = WebPlatform::try_new()
            .expect("unsupported features")
            .preferences()
            .expect("unknown observation");
        assert_eq!(unknown.high_contrast(), None, "neither feature is known");
        assert_eq!(locales(&unknown), None, "no language is not an empty list");
    }
    set_languages(Vec::new(), "de-DE".into());
    {
        let fallback = WebPlatform::try_new()
            .expect("fallback source")
            .preferences()
            .expect("fallback observation");
        assert_eq!(
            locales(&fallback),
            Some(vec!["de-DE".to_owned()]),
            "navigator.language stands in for an empty list"
        );
    }
    set_contrast("no-preference".into(), false.into());
    set_languages(vec!["en-US".to_owned()], "en-US".into());

    let owner = Rc::new(RefCell::new(None));
    let installed = Rc::clone(&owner);
    let wakes = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&wakes);
    Box::new(WebPlatform::try_new().expect("browser source"))
        .run(crate::app::on_ready(move |capability| {
            capability.on_wake(Box::new(move || {
                observed.fetch_add(1, Ordering::SeqCst);
            }));
            installed.replace(Some(capability));
            Ok(())
        }))
        .expect("browser loop");
    let sample = || {
        owner
            .borrow()
            .as_ref()
            .expect("owner")
            .preferences()
            .expect("observation")
    };
    next_task().await.expect("the turn a new owner has");
    assert_eq!(sample().high_contrast(), Some(false));
    for (contrast, forced, expected) in [
        ("more", Some(false), Some(true)),
        ("no-preference", Some(true), Some(true)),
        ("less", Some(false), Some(false)),
        ("custom", None, None),
    ] {
        let before = wakes.load(Ordering::SeqCst);
        set_contrast(contrast.into(), forced.map_or(JsValue::NULL, JsValue::from));
        next_task().await.expect("owner task");
        assert!(
            wakes.load(Ordering::SeqCst) > before,
            "{contrast}: a change wakes the owner"
        );
        assert_eq!(
            sample().high_contrast(),
            expected,
            "{contrast}, forced colors {forced:?}"
        );
    }
    let before = wakes.load(Ordering::SeqCst);
    set_languages(
        vec!["fr-CA".to_owned(), "en--US".to_owned(), "en-US".to_owned()],
        "fr-CA".into(),
    );
    next_task().await.expect("owner task");
    assert!(
        wakes.load(Ordering::SeqCst) > before,
        "languagechange wakes the owner"
    );
    assert_eq!(
        locales(&sample()),
        Some(vec!["fr-CA".to_owned(), "en-US".to_owned()])
    );

    owner
        .borrow()
        .as_ref()
        .expect("owner")
        .proxy()
        .request_quit()
        .expect("quit");
    next_task().await.expect("quit task");
    assert_eq!(listener_count(), 0, "quit removes every listener");
    let retired = wakes.load(Ordering::SeqCst);
    set_languages(vec!["ja-JP".to_owned()], "ja-JP".into());
    next_task().await.expect("late task");
    assert_eq!(
        wakes.load(Ordering::SeqCst),
        retired,
        "a late languagechange is inert"
    );
}

fn counter_owner() -> (flui_native::OwnerPlatform, Arc<AtomicUsize>) {
    let retained = Rc::new(RefCell::new(None));
    let installed = Rc::clone(&retained);
    let wakes = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&wakes);
    Box::new(WebPlatform::try_new().expect("successor source"))
        .run(crate::app::on_ready(move |owner| {
            owner.on_wake(Box::new(move || {
                observed.fetch_add(1, Ordering::SeqCst);
            }));
            installed.replace(Some(owner));
            Ok(())
        }))
        .expect("successor loop");
    let owner = retained.borrow_mut().take().expect("successor owner");
    (owner, wakes)
}

/// The web host runs the scenario every host's clipboard runs and fails it as
/// [`CONCEALED_WRITES`]: the Clipboard API has no way to keep an entry out of the
/// clipboard's history, so a concealed write pastes back as an ordinary one
/// (ADR-0152 §6).
#[wasm_bindgen_test]
fn a_concealed_write_is_an_ordinary_one_on_the_web() {
    use flui_native::testing::clipboard::{
        CONCEALED_WRITES, a_concealed_write_stays_out_of_history, read_at_once,
    };
    use flui_native::testing::gap::expect_fail;

    install_probe();
    let _probe = Probe;
    let platform = WebPlatform::try_new().expect("browser source");
    let clipboard = platform.clipboard();
    expect_fail(
        CONCEALED_WRITES,
        a_concealed_write_stays_out_of_history(&*clipboard, read_at_once),
    );
}

/// A loop that runs after another loop's quit was posted, and before it was
/// delivered, leaves that quit reaching the first loop: each loop's wake finds
/// its own loop on the page.
#[wasm_bindgen_test]
async fn a_quit_posted_before_a_second_loop_runs_reaches_the_first() {
    install_probe();
    let _probe = Probe;
    let (first, _) = counter_owner();
    first.proxy().request_quit().expect("first quit");
    let (second, second_wakes) = counter_owner();
    assert_eq!(listener_count(), 2 * LISTENERS, "both loops observe");
    next_task().await.expect("first quit task");
    assert!(first.preferences().is_err(), "the first loop quit");
    assert_eq!(listener_count(), LISTENERS, "the first loop let go");
    assert_eq!(
        second_wakes.load(Ordering::SeqCst),
        1,
        "the turn a new owner has"
    );
    set_reduced(true);
    next_task().await.expect("second wake task");
    assert_eq!(
        second_wakes.load(Ordering::SeqCst),
        2,
        "the second loop runs"
    );
    second.proxy().request_quit().expect("second quit");
    next_task().await.expect("second quit task");
    assert_eq!(listener_count(), 0, "both loops let go");
}
