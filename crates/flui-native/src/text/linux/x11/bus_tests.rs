//! The X11 text input against a stand-in IBus on a private bus.
//!
//! The test starts a `dbus-daemon` of its own (skipped when none is
//! installed), where a stand-in owns IBus's portal and serves its
//! input contexts. A window of the text input is focused by a synthetic
//! `FocusIn`, its field is an in-memory store, and keys are handed to it as
//! the input hands them: what the stand-in takes, commits and composes
//! reaches the store, and what it lets through reaches the key's own
//! delivery, in the order the stand-in answered.

#![expect(
    clippy::disallowed_types,
    reason = "zbus's `interface` expansion names std's `HashMap` for the `a{sv}` dictionaries it serializes"
)]

use std::cell::{Cell, RefCell};
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

use flui_foundation::sync::CrossThreadMutex;
use flui_platform::WindowId;
use flui_platform::text::store::utf16::{Utf16Offset, Utf16Range};
use flui_platform::text::store::{Selection, TextStore, TextStoreHost};
use flui_testing::text_store_kit::InMemoryTextStore;
use web_time::Instant;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{self, FocusInEvent, NotifyDetail, NotifyMode};
use zbus::object_server::SignalEmitter;
use zbus::{ObjectServer, OwnedObjectPath, Variant, interface};

use super::bus::{Bus, CREATE_TIMEOUT, ContextId, DBusDict, MAX_HEARD, MAX_WAITING, Reach};
use super::{WindowText, X11Ime};
use crate::owner::linux::x11::{ForwardedKey, KeyTypist, LoopText, WindowRef, WindowScale, X11Key};
use crate::text::TextInput;
use crate::text::linux::input_context::{Daemon, Endpoint, MAX_HELD_KEYS};

/// IBus's portal, as the session bus names it.
const PORTAL: &str = "org.freedesktop.portal.IBus";

/// Wait until `done`, failing after five seconds.
fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn services() -> tempfile::TempDir {
    tempfile::tempdir().expect("a directory for the services of a bus")
}

/// A private session bus, stopped when dropped.
struct PrivateBus {
    daemon: Child,
    address: String,
    /// Where it looks first for the services it starts.
    _services: tempfile::TempDir,
}

impl PrivateBus {
    fn start() -> Option<Self> {
        Self::with_services(services())
    }

    /// A bus that knows IBus's portal as a service it starts. Started, the
    /// service writes the file returned, and the bus waits for the portal's
    /// name to be owned.
    fn with_the_portal_installed() -> Option<(Self, PathBuf)> {
        let services = services();
        let started = services.path().join("started");
        let directory = services.path().join("dbus-1/services");
        std::fs::create_dir_all(&directory).expect("the services' directory");
        std::fs::write(
            directory.join(format!("{PORTAL}.service")),
            format!(
                "[D-BUS Service]\nName={PORTAL}\nExec=/bin/sh -c 'touch {}'\n",
                started.display()
            ),
        )
        .expect("the portal's service file");
        Some((Self::with_services(services)?, started))
    }

    fn with_services(services: tempfile::TempDir) -> Option<Self> {
        let daemon = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address"])
            .env("XDG_DATA_HOME", services.path())
            .stdout(Stdio::piped())
            .spawn();
        let Ok(mut daemon) = daemon else {
            eprintln!("skipped: no dbus-daemon to host a stand-in for IBus");
            return None;
        };
        let mut address = String::new();
        BufReader::new(daemon.stdout.take()?)
            .read_line(&mut address)
            .ok()?;
        let address = address.trim().to_owned();
        (!address.is_empty()).then_some(Self {
            daemon,
            address,
            _services: services,
        })
    }

    fn stop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

impl Drop for PrivateBus {
    fn drop(&mut self) {
        self.stop();
    }
}

/// What the stand-in heard, in order.
type Heard = Arc<CrossThreadMutex<Vec<String>>>;

/// The stand-in's `org.freedesktop.IBus.Portal`: it hands out input contexts.
struct StandInBus {
    heard: Heard,
    made: AtomicU32,
    /// How long making a context takes, in milliseconds.
    delay: Arc<AtomicU64>,
    /// How long answering a focus takes, in milliseconds.
    focus_delay: Arc<AtomicU64>,
}

#[interface(name = "org.freedesktop.IBus.Portal")]
impl StandInBus {
    async fn create_input_context(
        &self,
        #[zbus(object_server)] server: &ObjectServer,
        client: String,
    ) -> OwnedObjectPath {
        self.heard.lock().push(format!("context for {client}"));
        let delay = self.delay.load(Ordering::SeqCst);
        if delay > 0 {
            async_io::Timer::after(Duration::from_millis(delay)).await;
        }
        let number = self.made.fetch_add(1, Ordering::SeqCst);
        let path = format!("/org/freedesktop/IBus/InputContext_{number}");
        server
            .at(
                path.as_str(),
                StandInContext {
                    heard: Arc::clone(&self.heard),
                    content: (0, 0),
                    focus_delay: Arc::clone(&self.focus_delay),
                },
            )
            .await
            .expect("the stand-in serves its context");
        server
            .at(
                path.as_str(),
                StandInService {
                    heard: Arc::clone(&self.heard),
                },
            )
            .await
            .expect("the stand-in serves its context's service");
        OwnedObjectPath::try_from(path).expect("a valid path")
    }
}

/// The stand-in's `org.freedesktop.IBus.Service` on each context.
struct StandInService {
    heard: Heard,
}

#[interface(name = "org.freedesktop.IBus.Service")]
impl StandInService {
    fn destroy(&self) {
        self.heard.lock().push("destroy".to_owned());
    }
}

/// An IBusText of `text`, as the daemon sends it.
fn ibus_text(text: &str) -> Variant<'static> {
    Variant::from((
        "IBusText",
        DBusDict::<String, Variant<'static>>::new(),
        text.to_owned(),
        Variant::from((
            "IBusAttrList",
            DBusDict::<String, Variant<'static>>::new(),
            Vec::<Variant<'static>>::new(),
        )),
    ))
}

/// The keysyms the stand-in's engine answers for.
const COMMITS: u32 = 'a' as u32;
const SLOW: u32 = 'c' as u32;
const DELETES: u32 = 'x' as u32;
const ASKS: u32 = 'r' as u32;
const FLOODS: u32 = 'm' as u32;
const COMPOSES: u32 = 'p' as u32;
const LATE: u32 = 'l' as u32;
const COLD: u32 = 'k' as u32;
const FORWARDS: u32 = 'f' as u32;
const FORWARDS_LATE: u32 = 'g' as u32;

/// How long a key waits for its answer here: less than an application's, as
/// several cases wait it out.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(1);

/// How long the stand-in takes to answer `c`: past what the bus task awaits.
const SLOW_ANSWER: Duration = ANSWER_TIMEOUT.saturating_mul(3);

/// What the stand-in's engine forwards for `f`: a shifted `F` on the
/// kernel's key code of F (33).
const FORWARDED: (u32, u32, u32) = ('F' as u32, 33, 1);

/// One input context of the stand-in: an engine that commits "あ" for `a`,
/// lets `b` through, answers `c` after [`SLOW_ANSWER`], composes "にほ" for `p`,
/// commits "寒" for `k` after half of [`ANSWER_TIMEOUT`] and "遅" for `l` after
/// twice of it, deletes three characters before the
/// cursor and one after for `x`, asks for the field for `r`, forwards a
/// shifted `F` for `f` at once and a shifted `G` for `g` after 150 ms, and for `m`
/// commits "x" more times than the owner queues before it answers.
struct StandInContext {
    heard: Heard,
    content: (u32, u32),
    /// How long answering a focus takes, in milliseconds.
    focus_delay: Arc<AtomicU64>,
}

#[interface(name = "org.freedesktop.IBus.InputContext")]
impl StandInContext {
    async fn process_key_event(
        &self,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
        keyval: u32,
        keycode: u32,
        state: u32,
    ) -> bool {
        self.heard
            .lock()
            .push(format!("key {keyval} {keycode} {state}"));
        let release = state & (1 << 30) != 0;
        match keyval {
            COMMITS if !release => {
                Self::commit_text(&emitter, ibus_text("あ"))
                    .await
                    .expect("the stand-in commits");
                true
            }
            COMPOSES if !release => {
                Self::update_preedit_text(&emitter, ibus_text("にほ"), 1, true)
                    .await
                    .expect("the stand-in composes");
                true
            }
            SLOW => {
                // Handlers run on zbus's own executor.
                async_io::Timer::after(SLOW_ANSWER).await;
                true
            }
            COLD if !release => {
                async_io::Timer::after(ANSWER_TIMEOUT / 2).await;
                Self::commit_text(&emitter, ibus_text("寒"))
                    .await
                    .expect("the stand-in commits");
                true
            }
            LATE if !release => {
                async_io::Timer::after(ANSWER_TIMEOUT * 2).await;
                Self::commit_text(&emitter, ibus_text("遅"))
                    .await
                    .expect("the stand-in commits late");
                self.heard.lock().push("late commit".to_owned());
                true
            }
            DELETES if !release => {
                Self::delete_surrounding_text(&emitter, -3, 4)
                    .await
                    .expect("the stand-in deletes");
                true
            }
            ASKS if !release => {
                Self::require_surrounding_text(&emitter)
                    .await
                    .expect("the stand-in asks for the field");
                true
            }
            FLOODS if !release => {
                for _ in 0..=MAX_HEARD {
                    Self::commit_text(&emitter, ibus_text("x"))
                        .await
                        .expect("the stand-in commits");
                }
                self.heard.lock().push("flooded".to_owned());
                async_io::Timer::after(Duration::from_millis(150)).await;
                self.heard.lock().push("answered".to_owned());
                true
            }
            FORWARDS_LATE if !release => {
                async_io::Timer::after(Duration::from_millis(150)).await;
                Self::forward_key_event(&emitter, u32::from('G'), 34, 1)
                    .await
                    .expect("the stand-in forwards a key late");
                self.heard.lock().push("late forward".to_owned());
                true
            }
            FORWARDS if !release => {
                let (keysym, keycode, state) = FORWARDED;
                Self::forward_key_event(&emitter, keysym, keycode, state)
                    .await
                    .expect("the stand-in forwards a key");
                true
            }
            COMMITS | COMPOSES | COLD | DELETES | ASKS | FLOODS | FORWARDS | FORWARDS_LATE => true,
            _ => false,
        }
    }

    async fn focus_in(&self) {
        self.heard.lock().push("focus in".to_owned());
        let delay = self.focus_delay.load(Ordering::SeqCst);
        if delay > 0 {
            async_io::Timer::after(Duration::from_millis(delay)).await;
        }
    }

    fn focus_out(&self) {
        self.heard.lock().push("focus out".to_owned());
    }

    fn reset(&self) {
        self.heard.lock().push("reset".to_owned());
    }

    fn set_capabilities(&self, capabilities: u32) {
        self.heard
            .lock()
            .push(format!("capabilities {capabilities}"));
    }

    fn set_surrounding_text(&self, text: Variant<'_>, cursor: u32, anchor: u32) {
        let text = super::bus::ibus_text_of(&text).unwrap_or_default();
        self.heard
            .lock()
            .push(format!("surrounding {text:?} {cursor} {anchor}"));
    }

    fn set_cursor_location(&self, x: i32, y: i32, width: i32, height: i32) {
        self.heard
            .lock()
            .push(format!("cursor {x} {y} {width} {height}"));
    }

    #[zbus(property)]
    fn content_type(&self) -> (u32, u32) {
        self.content
    }

    #[zbus(property)]
    fn set_content_type(&mut self, content: (u32, u32)) {
        self.content = content;
        self.heard
            .lock()
            .push(format!("content {} {}", content.0, content.1));
    }

    #[zbus(signal)]
    async fn commit_text(emitter: &SignalEmitter<'_>, text: Variant<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn update_preedit_text(
        emitter: &SignalEmitter<'_>,
        text: Variant<'_>,
        cursor: u32,
        visible: bool,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn delete_surrounding_text(
        emitter: &SignalEmitter<'_>,
        offset: i32,
        chars: u32,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn require_surrounding_text(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn forward_key_event(
        emitter: &SignalEmitter<'_>,
        keyval: u32,
        keycode: u32,
        state: u32,
    ) -> zbus::Result<()>;
}

/// The keys delivered to the window, each with the field's text as it went.
type Delivered = Rc<RefCell<Vec<(char, String)>>>;

/// The window's input as the forwarded keys reach it: each is delivered with
/// the field's text as it went, and kept as the input method stated it.
struct ForwardedKeys {
    delivered: Delivered,
    store: Rc<InMemoryTextStore>,
    keys: RefCell<Vec<(WindowRef, ForwardedKey)>>,
}

impl KeyTypist for ForwardedKeys {
    fn type_key(&self, window: WindowRef, key: ForwardedKey) {
        let typed = char::from_u32(key.keysym).expect("the stand-in forwards a character");
        self.delivered.borrow_mut().push((typed, self.store.text()));
        self.keys.borrow_mut().push((window, key));
    }
}

/// Where IBus's portal is as the text input starts.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Portal {
    /// On the bus.
    Runs,
    /// A service the bus starts, in a session that names IBus.
    Installed,
}

/// Where the bus task wakes the owner: it stops there while a test holds `shut`.
struct WakeGate {
    shut: CrossThreadMutex<()>,
    /// The task came while it was shut.
    stopped: AtomicBool,
}

impl WakeGate {
    fn pass(&self) {
        if self.shut.try_lock().is_none() {
            self.stopped.store(true, Ordering::SeqCst);
            drop(self.shut.lock());
        }
    }
}

/// The text input with one window, its field `store`, served by a stand-in
/// IBus on a private bus.
struct Rig {
    bus: PrivateBus,
    server: zbus::Connection,
    runtime: tokio::runtime::Runtime,
    ime: X11Ime,
    window: WindowRef,
    text: Rc<WindowText>,
    store: Rc<InMemoryTextStore>,
    heard: Heard,
    delivered: Delivered,
    /// The window's input, which the forwarded keys reach.
    typist: Rc<ForwardedKeys>,
    /// How long the stand-in takes to make a context, in milliseconds.
    create_delay: Arc<AtomicU64>,
    /// How long the stand-in takes to answer a focus, in milliseconds.
    focus_delay: Arc<AtomicU64>,
    gate: Arc<WakeGate>,
}

impl Rig {
    fn start() -> Option<Self> {
        Self::start_where(Portal::Runs)
    }

    fn start_where(portal: Portal) -> Option<Self> {
        let (bus, started) = match portal {
            Portal::Runs => (PrivateBus::start()?, None),
            Portal::Installed => {
                let (bus, started) = PrivateBus::with_the_portal_installed()?;
                (bus, Some(started))
            }
        };
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("a runtime");
        let heard = Heard::default();
        let create_delay = Arc::new(AtomicU64::new(0));
        let focus_delay = Arc::new(AtomicU64::new(0));
        let server = runtime
            .block_on(
                zbus::connection::Builder::address(bus.address.as_str())
                    .serve_at(
                        "/org/freedesktop/IBus",
                        StandInBus {
                            heard: Arc::clone(&heard),
                            made: AtomicU32::new(0),
                            delay: Arc::clone(&create_delay),
                            focus_delay: Arc::clone(&focus_delay),
                        },
                    )
                    .build(),
            )
            .expect("the stand-in serves on the bus");
        let own_name = || {
            runtime
                .block_on(server.request_name(PORTAL))
                .expect("the stand-in owns the portal's name");
        };
        if portal == Portal::Runs {
            own_name();
        }
        let reach = Reach::Address {
            endpoint: Endpoint {
                daemon: Daemon::IBus,
                named: portal == Portal::Installed,
            },
            address: bus.address.clone(),
        };
        let gate = Arc::new(WakeGate {
            shut: CrossThreadMutex::new(()),
            stopped: AtomicBool::new(false),
        });
        let ime = X11Ime::with_bus(
            None,
            Bus::start(
                runtime.handle(),
                reach,
                ANSWER_TIMEOUT,
                Box::new({
                    let gate = Arc::clone(&gate);
                    move || gate.pass()
                }),
            ),
        );
        if let Some(started) = started {
            wait_for("the bus starts the portal", || started.exists());
            own_name();
        }
        let window = WindowRef {
            xid: 7,
            id: WindowId::try_from_raw(1).expect("a nonzero window id"),
        };
        let text = Rc::new(WindowText::new());
        let store = InMemoryTextStore::new("");
        let delivered = Delivered::default();
        let typist = Rc::new(ForwardedKeys {
            delivered: Rc::clone(&delivered),
            store: Rc::clone(&store),
            keys: RefCell::default(),
        });
        ime.window_opened(
            window,
            WindowScale::new(flui_foundation::geometry::DevicePixelRatio::ONE),
            Some(Rc::clone(&text) as _),
            Rc::downgrade(&typist) as std::rc::Weak<dyn KeyTypist>,
        );
        text.client()
            .expect("the window's client")
            .focus_store(Some(Rc::clone(&store) as Rc<dyn TextStore>));
        let rig = Self {
            bus,
            server,
            runtime,
            ime,
            window,
            text,
            store,
            heard,
            delivered,
            typist,
            create_delay,
            focus_delay,
            gate,
        };
        rig.ime.event(&focus(FocusInEvent {
            response_type: xproto::FOCUS_IN_EVENT,
            detail: NotifyDetail::NONLINEAR,
            sequence: 0,
            event: rig.window.xid,
            mode: NotifyMode::NORMAL,
        }));
        rig.settle("the input method hears the focus", || {
            rig.heard_any("focus in")
        });
        Some(rig)
    }

    /// Run the owner's turns until `done`, failing after five seconds.
    fn settle(&self, what: &str, done: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            self.ime.deliver(Instant::now());
            if done() {
                return;
            }
            assert!(Instant::now() < deadline, "timed out: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// How many things the stand-in heard start with `prefix`.
    fn heard_count(&self, prefix: &str) -> usize {
        self.heard
            .lock()
            .iter()
            .filter(|heard| heard.starts_with(prefix))
            .count()
    }

    /// The window takes the keyboard's focus again.
    fn focus_in(&self) {
        self.ime.event(&focus(FocusInEvent {
            response_type: xproto::FOCUS_IN_EVENT,
            detail: NotifyDetail::NONLINEAR,
            sequence: 0,
            event: self.window.xid,
            mode: NotifyMode::NORMAL,
        }));
    }

    fn heard_any(&self, prefix: &str) -> bool {
        self.heard
            .lock()
            .iter()
            .any(|heard| heard.starts_with(prefix))
    }

    /// A press of `key`, delivered to the window with the field's text as it
    /// goes.
    fn press(&self, key: char) {
        self.ime.key(self.key(key, false));
    }

    fn key(&self, key: char, release: bool) -> X11Key {
        let delivered = Rc::clone(&self.delivered);
        let store = Rc::clone(&self.store);
        X11Key {
            window: self.window,
            keysym: u32::from(key),
            keycode: 38,
            state: 0,
            release,
            time: 0,
            deliver: Box::new(move || delivered.borrow_mut().push((key, store.text()))),
        }
    }

    fn delivered(&self) -> Vec<(char, String)> {
        self.delivered.borrow().clone()
    }

    fn focus_out(&self) {
        self.ime.event(&Event::FocusOut(FocusInEvent {
            response_type: xproto::FOCUS_OUT_EVENT,
            detail: NotifyDetail::NONLINEAR,
            sequence: 0,
            event: self.window.xid,
            mode: NotifyMode::NORMAL,
        }));
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.ime.release();
        self.text.detach();
    }
}

fn focus(event: FocusInEvent) -> Event {
    Event::FocusIn(event)
}

#[test]
fn a_focused_field_is_stated_to_the_input_method() {
    let Some(rig) = Rig::start() else {
        return;
    };
    rig.settle("the field's state", || rig.heard_any("surrounding"));
    let heard = rig.heard.lock().clone();
    let at = |prefix: &str| heard.iter().position(|heard| heard.starts_with(prefix));
    assert!(
        at("capabilities 41").is_some(),
        "preedit, focus and surrounding text: {heard:?}"
    );
    assert!(at("focus in") < at("surrounding"), "{heard:?}");
    assert!(at("content 0 ").is_some(), "free text: {heard:?}");
}

#[test]
fn a_commit_reaches_the_field_before_the_key_let_through_after_it() {
    let Some(rig) = Rig::start() else {
        return;
    };
    rig.press('a');
    rig.press('b');
    rig.settle("the key let through", || !rig.delivered().is_empty());
    assert_eq!(
        rig.delivered(),
        [('b', "あ".to_owned())],
        "the taken key is not delivered, and the one after it finds the commit"
    );
    assert_eq!(rig.store.text(), "あ");
    rig.settle("the state after the commit", || {
        rig.heard_any("surrounding \"あ\" 1 1")
    });
}

#[test]
fn a_preedit_composes_in_the_field_and_leaves_with_the_focus() {
    let Some(rig) = Rig::start() else {
        return;
    };
    rig.press('p');
    rig.settle("the preedit", || rig.store.composition().is_some());
    assert_eq!(rig.store.text(), "にほ");
    rig.focus_out();
    assert_eq!(rig.store.text(), "", "the preedit leaves with the focus");
    assert!(rig.store.composition().is_none());
    rig.settle("the input method hears the focus go", || {
        rig.heard_any("focus out")
    });
}

#[test]
fn a_key_unanswered_in_time_goes_as_typed_and_keeps_its_place() {
    let Some(rig) = Rig::start() else {
        return;
    };
    let pressed = Instant::now();
    rig.press('c');
    rig.press('b');
    assert!(
        rig.delivered().is_empty(),
        "the second key waits behind the first"
    );
    rig.settle("the overdue key", || rig.delivered().len() == 2);
    assert!(
        pressed.elapsed() < SLOW_ANSWER,
        "delivered at the deadline, not at the late answer"
    );
    assert!(pressed.elapsed() >= ANSWER_TIMEOUT);
    assert_eq!(
        rig.delivered(),
        [('c', String::new()), ('b', String::new())]
    );
    // The late answer that `c` was taken finds no key waiting.
    std::thread::sleep(SLOW_ANSWER);
    rig.ime.deliver(Instant::now());
    rig.press('b');
    rig.settle("the next key", || rig.delivered().len() == 3);
}

#[test]
fn keys_held_for_a_window_go_as_it_loses_the_focus() {
    let Some(rig) = Rig::start() else {
        return;
    };
    rig.press('c');
    rig.press('b');
    rig.focus_out();
    assert_eq!(
        rig.delivered(),
        [('c', String::new()), ('b', String::new())],
        "delivered at once, in order"
    );
}

#[test]
fn a_key_after_the_input_method_went_goes_as_typed() {
    let Some(mut rig) = Rig::start() else {
        return;
    };
    rig.bus.stop();
    // Once the context is lost, a key is not asked: it goes to the window as
    // it comes, behind nothing.
    rig.settle("a key goes as it comes", || {
        let before = rig.delivered().len();
        rig.press('a');
        rig.delivered().len() == before + 1
    });
    assert!(
        rig.delivered().iter().all(|(key, _)| *key == 'a'),
        "every key the input method would have taken reached the window"
    );
}

#[test]
fn a_panic_delivering_a_key_leaves_the_next_delivered() {
    let Some(rig) = Rig::start() else {
        return;
    };
    let delivered = Rc::clone(&rig.delivered);
    rig.press('c');
    rig.ime.key(X11Key {
        deliver: Box::new(move || {
            delivered.borrow_mut().push(('!', String::new()));
            panic!("a handler fails on a key");
        }),
        ..rig.key('b', false)
    });
    rig.press('b');
    let deadline = Instant::now() + Duration::from_secs(5);
    let caught = loop {
        let turn = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            rig.ime.deliver(Instant::now());
        }));
        if turn.is_err() {
            break true;
        }
        assert!(Instant::now() < deadline, "the overdue keys never went");
        std::thread::sleep(Duration::from_millis(5));
    };
    assert!(caught, "the handler's panic is raised again");
    assert_eq!(
        rig.delivered()
            .iter()
            .map(|(key, _)| *key)
            .collect::<String>(),
        "c!b",
        "the key after the one that panicked is delivered too"
    );
    rig.press('b');
    rig.settle("the next key", || rig.delivered().len() == 4);
}

/// An engine that takes its time at the first key, loading its dictionary,
/// still has the key: what it makes of it reaches the field, and the key is
/// not typed.
#[test]
fn a_key_an_engine_answers_slowly_is_the_engines() {
    let Some(rig) = Rig::start() else {
        return;
    };
    rig.press('k');
    rig.press('b');
    rig.settle("the key behind it", || !rig.delivered().is_empty());
    assert_eq!(rig.delivered(), [('b', "寒".to_owned())]);
}

/// A context is asked one thing at a time: the stand-in, as IBus, handles
/// calls made at once in any order, and a key it takes its time over would
/// come after the ones typed behind it.
#[test]
fn keys_typed_fast_reach_the_engine_in_their_order() {
    let Some(rig) = Rig::start() else {
        return;
    };
    rig.press('k');
    rig.press('a');
    rig.press('b');
    rig.settle("the last key", || !rig.delivered().is_empty());
    assert_eq!(rig.delivered(), [('b', "寒あ".to_owned())]);
}

/// What a field states keeps its place behind a key that waits: the engine
/// decides on the key by the text it was typed into, not by the text after.
#[test]
fn a_change_of_the_field_after_a_key_is_told_after_it() {
    let Some(rig) = Rig::start() else {
        return;
    };
    rig.settle("the field told", || rig.heard_any("cursor"));
    rig.press('k');
    rig.settle("the first key asked", || rig.heard_any("key 107"));
    let insert = |text| {
        rig.store
            .app_replace(Utf16Range::collapsed(Utf16Offset::new(0)), text);
        rig.ime.deliver(Instant::now());
    };
    insert("one ");
    rig.press('b');
    insert("two ");
    rig.settle("the field told after the key", || {
        rig.heard_any("surrounding \"two ")
    });
    let heard = rig.heard.lock();
    let at = |what: &str| heard.iter().position(|heard| heard.starts_with(what));
    let turns = [
        at("surrounding \"one "),
        at("key 98"),
        at("surrounding \"two "),
    ];
    assert!(
        turns.iter().all(Option::is_some) && turns.is_sorted(),
        "{heard:?}"
    );
}

/// A field that changes while the input method still has a call to answer is
/// told as it stands after it, not each change in turn.
#[test]
fn a_field_that_changes_meanwhile_is_told_as_it_stands() {
    let Some(rig) = Rig::start() else {
        return;
    };
    rig.settle("the field told", || rig.heard_any("cursor"));
    rig.press('k');
    rig.settle("the key asked", || rig.heard_any("key 107"));
    for text in ["one ", "two ", "three "] {
        rig.store
            .app_replace(Utf16Range::collapsed(Utf16Offset::new(0)), text);
        rig.ime.deliver(Instant::now());
    }
    rig.settle("the field told as it stands", || {
        rig.heard_any("surrounding \"three two one \"")
    });
    assert!(
        !rig.heard_any("surrounding \"one \"") && !rig.heard_any("surrounding \"two one \""),
        "{:?}",
        rig.heard.lock()
    );
}

#[test]
fn a_window_that_closes_delivers_its_keys_and_hears_nothing_more() {
    let Some(rig) = Rig::start() else {
        return;
    };
    rig.press('c');
    rig.ime.window_closed(rig.window);
    assert_eq!(rig.delivered(), [('c', String::new())]);
    rig.press('a');
    assert_eq!(
        rig.delivered().len(),
        2,
        "a key of no window it knows goes as typed"
    );
}

/// What the input method sent for a field reaches no field focused after
/// it: the focus asked of it fences what it sent before, and what it sends
/// once it answered reaches the new field.
#[test]
fn an_edit_sent_for_the_field_before_reaches_not_the_next() {
    let Some(rig) = Rig::start() else {
        return;
    };
    rig.press('a');
    // The commit is heard, and waits for the owner's turn, as the
    // application moves the focus to another field.
    let deadline = Instant::now() + Duration::from_secs(5);
    while !rig.heard_any("key 97") {
        assert!(
            Instant::now() < deadline,
            "the stand-in never heard the key"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(Duration::from_millis(100));
    let next = InMemoryTextStore::new("");
    rig.text
        .client()
        .expect("the window's client")
        .focus_store(Some(Rc::clone(&next) as Rc<dyn TextStore>));
    rig.settle("the input method hears the next field", || {
        rig.heard_count("focus in") == 2
    });
    let settled = Instant::now() + Duration::from_millis(200);
    rig.settle("the turns after", || Instant::now() >= settled);
    assert_eq!(
        next.text(),
        "",
        "the earlier field's commit reaches no field"
    );
    assert_eq!(rig.store.text(), "");
    rig.ime.key(X11Key {
        window: rig.window,
        keysym: u32::from('a'),
        keycode: 38,
        state: 0,
        release: false,
        time: 0,
        deliver: Box::new(|| {}),
    });
    rig.settle("the next field's commit", || next.text() == "あ");
}

/// A preedit the window's focus loss took out of the field is not composed
/// again by the next batch, which states no preedit of its own.
#[test]
fn a_preedit_ended_with_the_focus_is_not_composed_again() {
    let Some(rig) = Rig::start() else {
        return;
    };
    rig.press('p');
    rig.settle("the preedit", || rig.store.composition().is_some());
    rig.focus_out();
    assert_eq!(rig.store.text(), "");
    rig.focus_in();
    rig.settle("the input method hears the focus back", || {
        rig.heard_count("focus in") == 2
    });
    rig.press('a');
    rig.settle("the commit", || !rig.store.text().is_empty());
    assert_eq!(rig.store.text(), "あ", "the commit alone, no preedit");
    assert!(rig.store.composition().is_none());
}

/// A call the input method leaves unanswered is given up on: what the task
/// keeps for it goes, before the input method answers at all.
#[test]
fn a_call_unanswered_in_time_is_given_up_on() {
    let Some(rig) = Rig::start() else {
        return;
    };
    let awaited = || {
        rig.ime
            .bus
            .inbox()
            .awaited
            .load(std::sync::atomic::Ordering::Relaxed)
    };
    let pressed = Instant::now();
    for _ in 0..3 {
        rig.press('c');
    }
    rig.settle("the first call is sent", || awaited() == 1);
    rig.settle("the calls are given up on", || awaited() == 0);
    assert!(
        pressed.elapsed() < SLOW_ANSWER,
        "given up on before the input method answers: {:?}",
        pressed.elapsed()
    );
}

/// A window closed while the bus task is behind still has its context
/// destroyed: the close is not dropped with the requests the task could not
/// take.
#[test]
fn a_window_closed_while_the_bus_is_behind_still_destroys_its_context() {
    let Some(rig) = Rig::start() else {
        return;
    };
    let context = rig
        .ime
        .ime(|ime| ime.by_id(rig.window.id).map(|held| held.wire.context.get()))
        .expect("the window's context");
    let mut full = false;
    for _ in 0..1_000_000 {
        if !rig.ime.bus.send(context, super::bus::Request::FocusOut) {
            full = true;
            break;
        }
    }
    assert!(full, "the bus task fell behind");
    rig.ime.window_closed(rig.window);
    rig.settle("the context is destroyed", || rig.heard_any("destroy"));
}

/// What a field states while the bus task is behind is told once that has room for it, as
/// the field stands.
/// Red-check: drop what has no room, and the input method goes on by the text of before.
#[test]
fn a_field_that_changes_while_the_bus_is_behind_is_told_of_later() {
    let Some(rig) = Rig::start() else {
        return;
    };
    rig.settle("the field told", || rig.heard_any("cursor"));
    let wire = rig
        .ime
        .ime(|ime| ime.by_id(rig.window.id).map(|held| Rc::clone(&held.wire)))
        .expect("the window's wire");
    let waits = (0..100).any(|_| {
        // The task takes what it is sent meanwhile.
        let full = (0..1_000_000)
            .any(|_| !(rig.ime.bus).send(wire.context.get(), super::bus::Request::Reset));
        assert!(full, "the bus task fell behind");
        rig.store
            .app_replace(Utf16Range::collapsed(Utf16Offset::new(0)), "a");
        wire.owes()
    });
    assert!(waits, "a state with no room for it");
    let told = format!("surrounding \"{}\"", rig.store.text());
    rig.settle("the field told as it stands", || rig.heard_any(&told));
}

/// The input method going mid-composition ends the composition in the
/// field, which then takes keys as typed.
#[test]
fn a_composition_ends_as_the_input_method_goes() {
    let Some(mut rig) = Rig::start() else {
        return;
    };
    rig.press('p');
    rig.settle("the preedit", || rig.store.composition().is_some());
    rig.bus.stop();
    rig.settle("the composition ends", || rig.store.composition().is_none());
    rig.press('b');
    rig.settle("the key as typed", || !rig.delivered().is_empty());
}

/// A key the input method answers past its deadline goes as typed, and what
/// it commits for that key late reaches no field: the window's context is
/// replaced, and the field is stated to the new one.
#[test]
fn an_edit_for_a_key_already_typed_reaches_no_field() {
    let Some(rig) = Rig::start() else {
        return;
    };
    rig.press('l');
    rig.settle("the key as typed", || !rig.delivered().is_empty());
    rig.settle("the late commit", || rig.heard_any("late commit"));
    rig.settle("the field stated to a new context", || {
        rig.heard_count("context for") == 2 && rig.heard_any("destroy")
    });
    let settled = Instant::now() + Duration::from_millis(200);
    rig.settle("the turns after", || Instant::now() >= settled);
    assert_eq!(rig.store.text(), "", "the late commit types nothing");
    rig.press('a');
    rig.settle("the new context's commit", || rig.store.text() == "あ");
}

/// A composition the application completes is forgotten by the input method
/// too: its engine is reset.
#[test]
fn a_completed_composition_resets_the_engine() {
    let Some(rig) = Rig::start() else {
        return;
    };
    rig.press('p');
    rig.settle("the preedit", || rig.store.composition().is_some());
    let store: Rc<dyn TextStore> = Rc::clone(&rig.store) as _;
    let _ = rig
        .text
        .client()
        .expect("the window's client")
        .complete_composition(&store);
    assert_eq!(rig.store.text(), "にほ", "the preedit stays as text");
    rig.settle("the engine is reset", || rig.heard_any("reset"));
}

/// A key held mid-composition goes as typed to a field whose composition
/// already ended, which a field still composing would not take: whether the
/// input method left it unanswered or the window lost the focus.
#[test]
fn a_key_held_mid_composition_reaches_a_field_no_longer_composing() {
    for focus_lost in [false, true] {
        let Some(rig) = Rig::start() else {
            return;
        };
        rig.press('p');
        rig.settle("the preedit", || rig.store.composition().is_some());
        let composing = Rc::new(RefCell::new(Vec::new()));
        let mut key = rig.key('c', false);
        key.deliver = Box::new({
            let composing = Rc::clone(&composing);
            let store = Rc::clone(&rig.store);
            move || composing.borrow_mut().push(store.composition().is_some())
        });
        rig.ime.key(key);
        if focus_lost {
            rig.focus_out();
        }
        rig.settle("the key as typed", || !composing.borrow().is_empty());
        assert_eq!(
            *composing.borrow(),
            [false],
            "delivered after the composition ended (focus lost: {focus_lost})"
        );
    }
}

/// An input method that leaves a session bus still running is gone all the
/// same: its composition ends, and the field takes keys as typed.
#[test]
fn a_composition_ends_as_the_input_method_leaves_a_running_bus() {
    let Some(rig) = Rig::start() else {
        return;
    };
    rig.press('p');
    rig.settle("the preedit", || rig.store.composition().is_some());
    rig.runtime
        .block_on(rig.server.release_name("org.freedesktop.portal.IBus"))
        .expect("the stand-in lets its name go");
    rig.settle("the composition ends", || rig.store.composition().is_none());
    let pressed = Instant::now();
    rig.press('b');
    rig.settle("the key as typed", || !rig.delivered().is_empty());
    assert!(
        pressed.elapsed() < ANSWER_TIMEOUT,
        "no key waits on an input method that went"
    );
}

/// A context the input method makes after it was given up on is destroyed
/// when it arrives, so a slow daemon keeps none it was asked for.
#[test]
fn a_context_made_after_it_was_given_up_on_is_destroyed() {
    let Some(rig) = Rig::start() else {
        return;
    };
    let late = CREATE_TIMEOUT + Duration::from_millis(300);
    rig.create_delay.store(
        u64::try_from(late.as_millis()).expect("a short delay"),
        Ordering::SeqCst,
    );
    // A key left unanswered replaces the window's context: the old one is
    // destroyed and a new one asked for, which comes late.
    rig.press('l');
    rig.settle("the old context destroyed", || {
        rig.heard_count("destroy") == 1 && rig.heard_count("context for") == 2
    });
    let deadline = Instant::now() + late + Duration::from_secs(2);
    loop {
        rig.ime.deliver(Instant::now());
        if rig.heard_count("destroy") == 2 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the late context is never destroyed"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let before = rig.delivered().len();
    rig.press('b');
    assert_eq!(
        rig.delivered().len(),
        before + 1,
        "no key waits on a context given up on"
    );
}

/// A session that names IBus may have it running with its portal not started
/// yet: the bus is asked to start the portal, and the field composes.
#[test]
fn the_portal_of_an_input_method_the_session_names_is_started() {
    let Some(rig) = Rig::start_where(Portal::Installed) else {
        return;
    };
    rig.press('a');
    rig.settle("the commit", || rig.store.text() == "あ");
}

/// A session that names no input method starts none: IBus's portal is only
/// one it could have.
#[test]
fn an_input_method_the_session_does_not_name_is_not_started() {
    let Some((bus, started)) = PrivateBus::with_the_portal_installed() else {
        return;
    };
    let runtime = tokio::runtime::Runtime::new().expect("a runtime");
    let reach = Reach::Address {
        endpoint: Endpoint {
            daemon: Daemon::IBus,
            named: false,
        },
        address: bus.address.clone(),
    };
    let text = Bus::start(runtime.handle(), reach, ANSWER_TIMEOUT, Box::new(|| {}));
    let context = ContextId::default();
    text.open(context, 7);
    let mut heard = None;
    wait_for("the context refused", || {
        heard = text.inbox().take();
        heard.is_some()
    });
    assert_eq!(heard, Some(super::bus::Heard::Lost(context)));
    assert!(!started.exists(), "the bus started the portal");
}

/// A deletion the input method counts over a selection takes the selected
/// text with it.
#[test]
fn a_deletion_over_the_selection_takes_it_too() {
    let Some(rig) = Rig::start() else {
        return;
    };
    rig.store
        .app_replace(Utf16Range::collapsed(Utf16Offset::new(0)), "abcd");
    rig.store.app_select(Selection {
        anchor: Utf16Offset::new(1),
        active: Utf16Offset::new(3),
    });
    rig.settle("the field told", || {
        rig.heard_any("surrounding \"abcd\" 3 1")
    });
    rig.press('x');
    rig.settle("the deletion", || rig.store.text() != "abcd");
    assert_eq!(
        rig.store.text(),
        "",
        "three before the cursor and one after"
    );
}

/// An engine that asks for the field (attached after the field was told)
/// is told it again.
#[test]
fn an_engine_asking_for_the_field_is_told_it() {
    let Some(rig) = Rig::start() else {
        return;
    };
    rig.store
        .app_replace(Utf16Range::collapsed(Utf16Offset::new(0)), "abc");
    rig.settle("the field told", || rig.heard_any("surrounding \"abc\""));
    let told = rig.heard_count("surrounding \"abc\"");
    rig.press('r');
    rig.settle("the field told again", || {
        rig.heard_count("surrounding \"abc\"") > told
    });
}

/// A key a full hold lets go is typed as one overdue: the window's context
/// is replaced, so what the input method does with it late reaches no field.
#[test]
fn a_key_a_full_hold_lets_go_retires_its_context() {
    let Some(rig) = Rig::start() else {
        return;
    };
    for _ in 0..=MAX_HELD_KEYS {
        rig.press('c');
    }
    assert_eq!(
        rig.delivered().len(),
        MAX_HELD_KEYS + 1,
        "the window's keys go as typed with its context"
    );
    rig.settle("the field stated to a new context", || {
        rig.heard_count("context for") == 2 && rig.heard_any("destroy")
    });
}

/// An input method that sends more than the owner queues has its context
/// retired: an answer past the gap does not take a key whose edit was
/// dropped, which goes as typed.
#[test]
fn a_context_whose_edits_overflow_is_retired() {
    let Some(rig) = Rig::start() else {
        return;
    };
    // Delivered as of the press, so no deadline passes: only the gap
    // retires the context.
    let pressed = Instant::now();
    rig.press('m');
    let wait = |what: &str| {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !rig.heard_any(what) {
            assert!(Instant::now() < deadline, "timed out: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(30));
    };
    wait("flooded");
    let deadline = Instant::now() + Duration::from_secs(5);
    // Past the bound by the mark of what was dropped.
    while rig.ime.bus.inbox().queued() <= MAX_HEARD {
        assert!(
            Instant::now() < deadline,
            "timed out: the owner's queue overflowing"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    rig.ime.deliver(pressed);
    wait("answered");
    rig.ime.deliver(pressed);
    assert!(
        rig.delivered().iter().any(|(key, _)| *key == 'm'),
        "the key goes as typed"
    );
    rig.settle("the field stated to a new context", || {
        rig.heard_count("context for") == 2 && rig.heard_any("destroy")
    });
}

/// A composition left behind as the application focuses another field is
/// forgotten by the input method too: its engine is reset, so it does not
/// resume in the next field.
#[test]
fn a_composition_left_for_another_field_resets_the_engine() {
    let Some(rig) = Rig::start() else {
        return;
    };
    rig.press('p');
    rig.settle("the preedit", || rig.store.composition().is_some());
    let resets = rig.heard_count("reset");
    let next = InMemoryTextStore::new("");
    rig.text
        .client()
        .expect("the window's client")
        .focus_store(Some(Rc::clone(&next) as Rc<dyn TextStore>));
    rig.settle("the engine is reset", || rig.heard_count("reset") > resets);
}

/// A focus the bus could not take leaves the earlier field's edits fenced
/// off until the focus, sent again once the bus takes it, is answered. All that
/// states the field waits and goes with it, in order: that it holds a password too.
/// Red-check: drop what the bus has no room for, and the input method serves the
/// password as the text before.
#[test]
fn an_edit_for_the_field_before_an_unsent_focus_reaches_no_field() {
    let Some(rig) = Rig::start() else {
        return;
    };
    rig.press('a');
    let deadline = Instant::now() + Duration::from_secs(5);
    while !rig.heard_any("key 97") {
        assert!(
            Instant::now() < deadline,
            "the stand-in never heard the key"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(Duration::from_millis(100));
    let context = rig
        .ime
        .ime(|ime| ime.by_id(rig.window.id).map(|held| held.wire.context.get()))
        .expect("the window's context");
    let mut full = false;
    for _ in 0..1_000_000 {
        if !rig.ime.bus.send(context, super::bus::Request::FocusOut) {
            full = true;
            break;
        }
    }
    assert!(full, "the bus task fell behind");
    let resets = rig.heard_count("reset");
    let next = InMemoryTextStore::new("");
    next.set_protected(true);
    rig.text
        .client()
        .expect("the window's client")
        .focus_store(Some(Rc::clone(&next) as Rc<dyn TextStore>));
    let settled = Instant::now() + Duration::from_millis(300);
    rig.settle("the turns after", || Instant::now() >= settled);
    assert_eq!(
        next.text(),
        "",
        "the earlier field's commit reaches no field"
    );
    rig.settle("the next field's focus sent again", || {
        rig.heard_count("focus in") == 2
    });
    assert!(
        rig.heard_count("reset") > resets,
        "the engine is reset with the focus sent again"
    );
    rig.settle("the next field's purpose", || rig.heard_any("content 8 "));
    let heard = rig.heard.lock().clone();
    let last = |prefix| heard.iter().rposition(|heard| heard.starts_with(prefix));
    assert!(
        last("reset") < last("focus in") && last("focus in") < last("content 8 "),
        "in order: {:?}",
        &heard[heard.len().saturating_sub(6)..]
    );
}

/// A press of the pointer, which may move the caret, comes after the keys
/// typed before it: one still unanswered goes as typed first, and its late
/// answer edits nothing.
#[test]
fn a_pointer_press_comes_after_the_keys_typed_before_it() {
    let Some(rig) = Rig::start() else {
        return;
    };
    rig.press('c');
    assert!(rig.delivered().is_empty(), "the key waits for its answer");
    rig.ime.pointer_pressed(rig.window.xid);
    assert_eq!(
        rig.delivered(),
        [('c', String::new())],
        "typed before the press reaches the window"
    );
    rig.settle("the field stated to a new context", || {
        rig.heard_count("context for") == 2 && rig.heard_any("destroy")
    });
}

/// A key typed right after one that moves the field (a Tab the input method
/// lets through) reaches the next field: its edit, made for the field
/// before, is fenced off, so it goes as typed.
#[test]
fn a_key_typed_after_one_that_moves_the_field_reaches_the_next() {
    let Some(rig) = Rig::start() else {
        return;
    };
    let next = InMemoryTextStore::new("");
    let client = rig.text.client().expect("the window's client");
    let moved = Rc::clone(&next);
    // `b` is let through, and moves the focus as a Tab would.
    rig.ime.key(X11Key {
        window: rig.window,
        keysym: u32::from('b'),
        keycode: 38,
        state: 0,
        release: false,
        time: 0,
        deliver: Box::new(move || {
            client.focus_store(Some(Rc::clone(&moved) as Rc<dyn TextStore>));
        }),
    });
    rig.press('a');
    rig.settle("the key after the move", || {
        !rig.delivered().is_empty() || !next.text().is_empty()
    });
    assert_eq!(
        rig.delivered(),
        [('a', String::new())],
        "the key goes as typed, its edit for the field before fenced off"
    );
    assert_eq!(rig.store.text(), "", "nothing reaches the field before");
}

/// A key the bus refuses mid-composition goes as typed to a field no longer
/// composing, which would not take it otherwise.
#[test]
fn a_key_the_bus_refuses_mid_composition_reaches_a_field_no_longer_composing() {
    let Some(rig) = Rig::start() else {
        return;
    };
    rig.press('p');
    rig.settle("the preedit", || rig.store.composition().is_some());
    let context = rig
        .ime
        .ime(|ime| ime.by_id(rig.window.id).map(|held| held.wire.context.get()))
        .expect("the window's context");
    // The task stops as it wakes the owner, for a context no window has, and
    // takes nothing more: its queue, once full, is full for the key.
    let shut = rig.gate.shut.lock();
    let nobodys = (0..9).fold(context, |id, _| id.next());
    rig.ime.bus.open(nobodys, rig.window.xid);
    wait_for("the bus task stops", || {
        rig.gate.stopped.load(Ordering::SeqCst)
    });
    let moved = super::bus::Request::Cursor {
        x: 0,
        y: 0,
        width: 1,
        height: 1,
    };
    while rig.ime.bus.send(context, moved.clone()) {}
    let composing = Rc::new(Cell::new(None));
    let (seen, store) = (Rc::clone(&composing), Rc::clone(&rig.store));
    rig.ime.key(X11Key {
        window: rig.window,
        keysym: u32::from('b'),
        keycode: 38,
        state: 0,
        release: false,
        time: 0,
        deliver: Box::new(move || seen.set(Some(store.composition().is_some()))),
    });
    assert_eq!(
        composing.get(),
        Some(false),
        "the key goes at once, and the composition ends before it"
    );
    drop(shut);
}

/// A focus the input method leaves unanswered retires its context: what it
/// sends can no longer be told to be for the field it names.
#[test]
fn a_focus_unanswered_in_time_retires_its_context() {
    let Some(rig) = Rig::start() else {
        return;
    };
    let unanswered = u64::try_from(SLOW_ANSWER.as_millis()).expect("a short delay");
    rig.focus_delay.store(unanswered, Ordering::SeqCst);
    let next = InMemoryTextStore::new("");
    rig.text
        .client()
        .expect("the window's client")
        .focus_store(Some(Rc::clone(&next) as Rc<dyn TextStore>));
    rig.settle("the context retired", || {
        rig.heard_count("context for") >= 2 && rig.heard_any("destroy")
    });
    rig.focus_delay.store(0, Ordering::SeqCst);
}

/// A window moved on the screen tells the input method where its field's
/// caret is again, though the caret's place in the window stayed.
#[test]
fn a_window_moved_tells_the_caret_again() {
    let Some(rig) = Rig::start() else {
        return;
    };
    rig.settle("the caret told", || rig.heard_any("cursor"));
    let told = rig.heard_count("cursor");
    rig.ime
        .event(&Event::ConfigureNotify(xproto::ConfigureNotifyEvent {
            response_type: xproto::CONFIGURE_NOTIFY_EVENT,
            sequence: 0,
            event: rig.window.xid,
            window: rig.window.xid,
            above_sibling: x11rb::NONE,
            x: 40,
            y: 30,
            width: 200,
            height: 100,
            border_width: 0,
            override_redirect: false,
        }));
    rig.settle("the caret told again", || rig.heard_count("cursor") > told);
}

/// A context told more than it holds while the daemon makes it is retired:
/// its last focus may be among what went, and what it would send then could
/// never be told to be for the field.
#[test]
fn a_context_told_too_much_while_it_is_made_is_retired() {
    let Some(rig) = Rig::start() else {
        return;
    };
    rig.create_delay.store(3_000, Ordering::SeqCst);
    // A key left unanswered replaces the context, which the stand-in takes
    // its time to make.
    rig.press('c');
    rig.settle("a context asked for again", || {
        rig.heard_count("context for") == 2
    });
    let context = rig
        .ime
        .ime(|ime| ime.by_id(rig.window.id).map(|held| held.wire.context.get()))
        .expect("the window's context");
    for _ in 0..=MAX_WAITING {
        assert!(
            rig.ime.bus.send(context, super::bus::Request::FocusOut),
            "the bus takes the request"
        );
    }
    rig.settle("the context retired", || {
        rig.heard_count("context for") == 3
    });
    rig.create_delay.store(0, Ordering::SeqCst);
}

/// A key the input method forwards reaches the window as the key it made,
/// where it came in its stream: after the commit before it and before the
/// key typed after it.
#[test]
fn a_forwarded_key_is_typed_between_the_edits_around_it() {
    let Some(rig) = Rig::start() else {
        return;
    };
    rig.press('a');
    rig.press('f');
    rig.press('b');
    rig.settle("the key let through", || rig.delivered().len() == 2);
    assert_eq!(
        rig.delivered(),
        [('F', "あ".to_owned()), ('b', "あ".to_owned())],
        "the forwarded key comes after the commit and before the key behind the one it answers"
    );
    let (keysym, keycode, state) = FORWARDED;
    assert_eq!(
        rig.typist.keys.borrow().as_slice(),
        [(
            rig.window,
            ForwardedKey {
                keysym,
                keycode: Some(u8::try_from(keycode + 8).expect("an X key code")),
                state: u16::try_from(state).expect("a core mask"),
                release: false,
            }
        )],
        "IBus's kernel key code is the X one less eight, and its state the core mask"
    );
}

/// A key the input method forwards while the field moves (the application
/// focuses another field before the answer is applied) is typed once: the
/// key it answers is taken, not typed beside it as a key whose edit was
/// made for a field that went.
#[test]
fn a_key_forwarded_as_the_field_moves_is_typed_once() {
    let Some(rig) = Rig::start() else {
        return;
    };
    rig.press('f');
    // The forward and the answer are heard, and wait for the owner's turn,
    // as the application moves the focus to another field.
    let deadline = Instant::now() + Duration::from_secs(5);
    while !rig.heard_any("key 102") {
        assert!(
            Instant::now() < deadline,
            "the stand-in never heard the key"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(Duration::from_millis(100));
    let next = InMemoryTextStore::new("");
    rig.text
        .client()
        .expect("the window's client")
        .focus_store(Some(Rc::clone(&next) as Rc<dyn TextStore>));
    rig.settle("the input method hears the next field", || {
        rig.heard_count("focus in") == 2
    });
    let settled = Instant::now() + Duration::from_millis(300);
    rig.settle("the turns after", || Instant::now() >= settled);
    assert_eq!(
        rig.delivered(),
        [('F', String::new())],
        "the forwarded key, and not the key it answers"
    );
}

/// A key the input method forwards for one that already went as typed (the
/// window lost the focus while the input method decided) reaches no window:
/// it would type the key twice.
#[test]
fn a_key_forwarded_after_its_key_went_as_typed_reaches_no_window() {
    let Some(rig) = Rig::start() else {
        return;
    };
    rig.press('g');
    rig.focus_out();
    rig.settle("the key goes as the window leaves", || {
        rig.delivered() == [('g', String::new())]
    });
    rig.settle("the late forward", || rig.heard_any("late forward"));
    let settled = Instant::now() + Duration::from_millis(200);
    rig.settle("the turns after", || Instant::now() >= settled);
    assert!(
        rig.typist.keys.borrow().is_empty(),
        "the forward for a key typed already reaches no window"
    );
    assert_eq!(rig.delivered(), [('g', String::new())]);
}

/// What each daemon's forwarded key states: IBus's kernel key code is the X
/// one less eight and 0 names none, its release is a bit above the mask;
/// both daemons' Super and Meta above the core mask are `Mod4`, and their
/// other marks there hold no modifier.
#[test]
fn a_forwarded_keys_values_are_read_as_each_daemon_states_them() {
    use super::bus::{fcitx_forwarded, ibus_forwarded, x_modifier_mask};

    let f = u32::from('F');
    assert_eq!(
        ibus_forwarded(f, 33, 0x01),
        ForwardedKey {
            keysym: f,
            keycode: Some(41),
            state: 0x01,
            release: false,
        }
    );
    let released = ibus_forwarded(f, 0, 0x04 | (1 << 30) | (1 << 25));
    assert_eq!(released.keycode, None, "0 names no key");
    assert_eq!(
        released.state, 0x04,
        "the release and IBus's marks are no modifier"
    );
    assert!(released.release);
    assert_eq!(
        ibus_forwarded(f, 248, 0).keycode,
        None,
        "past the X key codes"
    );
    assert_eq!(ibus_forwarded(f, 247, 0).keycode, Some(255));
    assert_eq!(
        fcitx_forwarded(f, 0x01 | (1 << 28), true),
        ForwardedKey {
            keysym: f,
            keycode: None,
            state: 0x41,
            release: true,
        }
    );
    assert_eq!(x_modifier_mask(1 << 26), 0x40, "Super above the mask");
    assert_eq!(x_modifier_mask((1 << 24) | (1 << 31)), 0, "handled, repeat");
}
