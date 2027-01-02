//! The Linux status icon end to end, against a stand-in watcher and panel on a
//! private bus (ADR-0534): who is told of the icon, what a panel reads, and what
//! the application hears.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use flui_foundation::sync::CrossThreadMutex;
use flui_platform::menu::{Menu, MenuCommand, MenuEntry};
use flui_platform::{IconImage, WindowIcon};
use flui_system::status_icon::{
    Presence, StatusEvent, StatusIcon, StatusIconCapability, StatusIconId, StatusItem,
    StatusPicture,
};
use flui_system::testing::PortalOnBus;
use flui_testing::host::HeadlessHost;
use futures_util::StreamExt as _;
use zbus::message::Header;
use zbus::{OwnedVariant, Variant};

use crate::acquire;
use crate::portal::{PrivateBus, pump_until};

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const ITEM: &str = "org.kde.StatusNotifierItem";
const MENU: &str = "com.canonical.dbusmenu";
const ITEM_PATH: &str = "/StatusNotifierItem";
const MENU_PATH: &str = "/StatusNotifierItem/Menu";

#[derive(Clone, Debug, PartialEq, Eq)]
enum Do {
    Open,
    Pause,
    Quit,
}

#[derive(Default)]
struct WatcherState {
    /// The connections whose icon was registered, in order.
    items: CrossThreadMutex<Vec<String>>,
    has_panel: AtomicBool,
    /// Whether the watcher looks at an icon before it answers that it took it.
    looks_first: AtomicBool,
    /// Whether the watcher goes as it is asked for its panel, and answers after.
    goes_when_asked: AtomicBool,
    /// Whether the watcher never says if a panel shows its icons.
    hangs: AtomicBool,
    /// A panel registers while the watcher is asked for one, which it still denies.
    panel_comes_when_asked: AtomicBool,
}

struct Watcher(Arc<WatcherState>);

#[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
impl Watcher {
    async fn register_status_notifier_item(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
        service: String,
    ) {
        assert_eq!(service, ITEM_PATH);
        let sender = header.sender().expect("a bus names senders").to_string();
        if self.0.looks_first.load(Ordering::Relaxed) {
            let title = get(connection, &sender, ITEM_PATH, ITEM, "Title").await;
            assert!(title.is_ok(), "{title:?}");
        }
        self.0.items.lock().push(sender);
    }

    #[zbus(property)]
    async fn is_status_notifier_host_registered(
        &self,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> bool {
        if self.0.goes_when_asked.load(Ordering::Relaxed) {
            connection.release_name(WATCHER).await.expect("let go");
        }
        if self.0.hangs.load(Ordering::Relaxed) {
            std::future::pending::<()>().await;
        }
        if self.0.panel_comes_when_asked.swap(false, Ordering::Relaxed) {
            self.0.has_panel.store(true, Ordering::Relaxed);
            let emitter = zbus::object_server::SignalEmitter::new(connection, WATCHER_PATH)
                .expect("an emitter");
            Self::status_notifier_host_registered(&emitter)
                .await
                .expect("said");
            // The icon hears of the panel with this question still out.
            #[expect(
                clippy::disallowed_methods,
                reason = "ADR-0634: the icon does not tell that it heard of the panel"
            )]
            std::thread::sleep(Duration::from_millis(100));
            return false;
        }
        self.0.has_panel.load(Ordering::Relaxed)
    }

    #[zbus(signal)]
    async fn status_notifier_host_registered(
        emitter: &zbus::object_server::SignalEmitter<'_>,
    ) -> zbus::Result<()>;
}

async fn get(
    connection: &zbus::Connection,
    owner: &str,
    path: &str,
    interface: &str,
    name: &str,
) -> zbus::Result<OwnedVariant> {
    let answer = connection
        .call_method(
            Some(owner),
            path,
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &(interface, name),
        )
        .await?;
    answer.body().deserialize()
}

/// A desktop's watcher and its panel, on one connection.
struct Desktop {
    connection: zbus::Connection,
    watcher_state: Arc<WatcherState>,
}

impl Desktop {
    fn start(bus: &PrivateBus, has_panel: bool, looks_first: bool) -> Self {
        let watcher_state = Arc::new(WatcherState::default());
        watcher_state.has_panel.store(has_panel, Ordering::Relaxed);
        watcher_state
            .looks_first
            .store(looks_first, Ordering::Relaxed);
        let connection = zruntime::block_on(async {
            zbus::connection::Builder::address(bus.address.as_str())
                .serve_at(WATCHER_PATH, Watcher(Arc::clone(&watcher_state)))
                .name(WATCHER)
                .method_timeout(Duration::from_secs(5))
                .build()
                .await
                .expect("the stand-in watcher")
        });
        Self {
            connection,
            watcher_state,
        }
    }

    /// Say that a panel registered.
    fn panel_came(&self) {
        zruntime::block_on(async {
            let emitter = zbus::object_server::SignalEmitter::new(&self.connection, WATCHER_PATH)
                .expect("an emitter");
            Watcher::status_notifier_host_registered(&emitter)
                .await
                .expect("said");
        });
    }

    fn item(&self) -> Option<String> {
        self.watcher_state.items.lock().last().cloned()
    }

    fn call<B, R>(&self, path: &str, interface: &str, method: &str, body: &B) -> zbus::Result<R>
    where
        B: serde::Serialize + zbus::DynamicType,
        R: serde::de::DeserializeOwned + zbus::Type,
    {
        let item = self.item().expect("an icon is registered");
        zruntime::block_on(async {
            let answer = self
                .connection
                .call_method(Some(item.as_str()), path, Some(interface), method, body)
                .await?;
            answer.body().deserialize()
        })
    }

    fn property(&self, path: &str, interface: &str, name: &str) -> OwnedVariant {
        let item = self.item().expect("an icon is registered");
        zruntime::block_on(get(&self.connection, &item, path, interface, name))
            .unwrap_or_else(|error| panic!("{interface}.{name}: {error}"))
    }

    /// The entries of the menu, its ids beside their labels, as a panel reads them.
    fn entries(&self) -> (u32, Vec<(i32, String)>) {
        type Layout = (i32, HashMap<String, OwnedVariant>, Vec<OwnedVariant>);
        let (revision, (_, _, children)): (u32, Layout) = self
            .call(
                MENU_PATH,
                MENU,
                "GetLayout",
                &(0_i32, -1_i32, Vec::<String>::new()),
            )
            .expect("the menu's layout");
        let entries = children
            .into_iter()
            .map(|child| {
                let (id, says, _) = Layout::try_from(child).expect("an entry");
                let label = says.get("label").map(|label| {
                    let label: &str = label.try_into().expect("a text");
                    label.to_owned()
                });
                (id, label.unwrap_or_default())
            })
            .collect();
        (revision, entries)
    }

    fn event(&self, id: i32, event: &str, time: u32) {
        self.call::<_, ()>(
            MENU_PATH,
            MENU,
            "Event",
            &(id, event, Variant::from(0), time),
        )
        .expect("the event is taken");
    }
}

fn icon(text: &str, entries: impl IntoIterator<Item = MenuEntry<Do>>) -> StatusIcon<Do> {
    // Half transparent red.
    let image = IconImage::try_new(1, vec![200, 0, 0, 128]).expect("one pixel");
    StatusIcon::new(
        StatusIconId::from_static("sync"),
        StatusPicture::colored(WindowIcon::try_new([image]).expect("an image")),
        text,
        Menu::try_new(entries).expect("a menu well formed"),
    )
}

fn entries(is_paused: bool) -> [MenuEntry<Do>; 3] {
    [
        MenuCommand::new("Open_it", Do::Open)
            .default_command()
            .into(),
        MenuCommand::new("Pause", Do::Pause)
            .checked(is_paused)
            .into(),
        MenuCommand::new("Quit", Do::Quit).into(),
    ]
}

fn shown(bus: &PrivateBus) -> (HeadlessHost, StatusItem<Do>) {
    let plugin = PortalOnBus::new(bus.address.as_str())
        .app_id("dev.flui.Tray")
        .call_timeout(Duration::from_secs(5));
    let (host, icons) = acquire::<StatusIconCapability>(&plugin);
    let icons = icons.expect("the bus provides status icons");
    let item = icons.show(icon("In step", entries(false))).expect("shown");
    (host, item)
}

fn next(host: &mut HeadlessHost, item: &mut StatusItem<Do>, what: &str) -> StatusEvent<Do> {
    let mut heard = None;
    pump_until(host, what, || {
        let next = std::pin::pin!(item.next_event());
        if let Poll::Ready(event) = next.poll(&mut Context::from_waker(Waker::noop())) {
            heard = Some(event);
        }
        heard.is_some()
    });
    heard.expect("pumped until it was heard")
}

#[test]
fn a_panel_shows_the_icon_and_its_choices_reach_the_application() {
    let bus = PrivateBus::start();
    // It reads the icon before it answers: the icon must not wait for it.
    let desktop = Desktop::start(&bus, true, true);
    let (mut host, mut item) = shown(&bus);
    let heard = next(&mut host, &mut item, "the panel shows the icon");
    assert_eq!(heard, StatusEvent::Presence(Presence::Shown));

    let read = |name| desktop.property(ITEM_PATH, ITEM, name);
    assert_eq!(<&str>::try_from(&read("Id")), Ok("dev.flui.Tray.sync"));
    assert_eq!(<&str>::try_from(&read("Title")), Ok("In step"));
    assert_eq!(bool::try_from(read("ItemIsMenu")), Ok(false));
    let pixmaps = Vec::<(i32, i32, Vec<u8>)>::try_from(read("IconPixmap")).expect("pictures");
    // The icon has one pixel: it goes as it is, once.
    let sizes: Vec<_> = pixmaps.iter().map(|it| (it.0, it.1, it.2.len())).collect();
    assert_eq!(sizes, [(1, 1, 4)]);
    assert_eq!(
        pixmaps[0].2[..4],
        [128, 200, 0, 0],
        "alpha, red, green, blue"
    );

    let (revision, menu) = desktop.entries();
    let labels: Vec<_> = menu.iter().map(|(_, label)| label.as_str()).collect();
    assert_eq!(labels, ["Open__it", "Pause", "Quit"]);
    // Several panels say that the menu closed before what was chosen in it.
    desktop.event(menu[1].0, "closed", 0);
    desktop.event(menu[1].0, "clicked", 7);
    let heard = next(&mut host, &mut item, "a choice");
    assert_eq!(heard, StatusEvent::Chosen(Do::Pause));
    desktop
        .call::<_, ()>(ITEM_PATH, ITEM, "Activate", &(0_i32, 0_i32))
        .expect("the press is taken");
    let heard = next(&mut host, &mut item, "a press");
    assert_eq!(heard, StatusEvent::Chosen(Do::Open));

    // A new list, and the panel still shows the one before.
    let [open, _, _] = entries(false);
    item.update(icon("Paused", [open])).expect("shown");
    pump_until(&mut host, "the panel reads the new menu", || {
        desktop.entries().1.len() == 1
    });
    assert!(
        desktop.entries().0 > revision,
        "the layout has a new number"
    );
    desktop.event(menu[2].0, "clicked", 0);
    let heard = next(&mut host, &mut item, "a choice in the menu before");
    assert_eq!(heard, StatusEvent::Chosen(Do::Quit));
}

#[test]
fn a_change_is_told_as_what_it_is() {
    let bus = PrivateBus::start();
    let desktop = Desktop::start(&bus, true, false);
    let (mut host, mut item) = shown(&bus);
    next(&mut host, &mut item, "the panel shows the icon");
    let signals = Arc::new(CrossThreadMutex::new(Vec::<String>::new()));
    let sender = desktop.item().expect("registered");
    let mut stream = zruntime::block_on(async {
        let rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .sender(sender.as_str())
            .build()
            .expect("a rule");
        zbus::MessageStream::for_match_rule(rule, &desktop.connection, None)
            .await
            .expect("listening")
    });
    let mut told = |count: usize| {
        zruntime::block_on(async {
            for _ in 0..count {
                let message = stream
                    .next()
                    .await
                    .expect("the bus runs")
                    .expect("a signal");
                let member = message.header().member().map(ToString::to_string);
                signals.lock().push(member.unwrap_or_default());
            }
        });
        std::mem::take(&mut *signals.lock())
    };

    item.update(icon("In step", entries(true))).expect("shown");
    assert_eq!(told(1), ["ItemsPropertiesUpdated"]);
    let [open, pause, _] = entries(true);
    item.update(icon("Nearly", [open, pause])).expect("shown");
    assert_eq!(told(3), ["LayoutUpdated", "NewTitle", "NewToolTip"]);
}

/// No watcher, a watcher without a panel, a panel, and then a watcher that starts
/// again.
#[test]
fn the_application_hears_whether_a_panel_shows_the_icon() {
    let bus = PrivateBus::start();
    let (mut host, mut item) = shown(&bus);
    let absent = StatusEvent::Presence(Presence::Absent);
    let present = StatusEvent::Presence(Presence::Shown);
    assert_eq!(next(&mut host, &mut item, "no watcher"), absent);

    let desktop = Desktop::start(&bus, false, false);
    assert_eq!(next(&mut host, &mut item, "a watcher alone"), absent);
    desktop
        .watcher_state
        .has_panel
        .store(true, Ordering::Relaxed);
    desktop.panel_came();
    assert_eq!(next(&mut host, &mut item, "a panel"), present);

    drop(desktop);
    assert_eq!(next(&mut host, &mut item, "the watcher ended"), absent);
    let again = Desktop::start(&bus, true, false);
    assert_eq!(next(&mut host, &mut item, "the watcher is back"), present);
    assert_eq!(again.watcher_state.items.lock().len(), 1);
}

/// A watcher that goes while it is asked whether a panel shows the icon answers that
/// one does. The answer comes after the news that it went, and would leave the
/// application sure of an icon nobody sees.
#[test]
fn an_answer_of_a_watcher_that_went_tells_nothing() {
    let bus = PrivateBus::start();
    let (mut host, mut item) = shown(&bus);
    let absent = StatusEvent::Presence(Presence::Absent);
    assert_eq!(next(&mut host, &mut item, "no watcher"), absent);
    let gone = Desktop::start(&bus, false, false);
    assert_eq!(next(&mut host, &mut item, "a watcher alone"), absent);
    gone.watcher_state.has_panel.store(true, Ordering::Relaxed);
    gone.watcher_state
        .goes_when_asked
        .store(true, Ordering::Relaxed);
    gone.panel_came();
    assert_eq!(next(&mut host, &mut item, "the watcher went"), absent);
    let _next = Desktop::start(&bus, false, false);
    assert_eq!(
        next(&mut host, &mut item, "another without a panel"),
        absent
    );
}

/// A panel that comes while the watcher is still asked about an earlier one is asked
/// about once more: the answer that is under way knows nothing of it.
#[test]
fn a_panel_that_comes_during_a_question_shows_the_icon() {
    let bus = PrivateBus::start();
    let (mut host, mut item) = shown(&bus);
    let absent = StatusEvent::Presence(Presence::Absent);
    assert_eq!(next(&mut host, &mut item, "no watcher"), absent);
    let desktop = Desktop::start(&bus, false, false);
    assert_eq!(next(&mut host, &mut item, "a watcher alone"), absent);
    (desktop.watcher_state.panel_comes_when_asked).store(true, Ordering::Relaxed);
    desktop.panel_came();
    // Of two answers that wait only the newest is told.
    let mut heard = next(&mut host, &mut item, "the answer under way");
    if heard == absent {
        heard = next(&mut host, &mut item, "the panel");
    }
    assert_eq!(heard, StatusEvent::Presence(Presence::Shown));
}

/// A watcher that hangs gives its name away and stays on the bus. The next one is told
/// of the icon at once, not when the call to the first times out.
#[test]
fn a_watcher_that_hangs_keeps_the_icon_from_no_other() {
    let bus = PrivateBus::start();
    let (mut host, mut item) = shown(&bus);
    let absent = StatusEvent::Presence(Presence::Absent);
    assert_eq!(next(&mut host, &mut item, "no watcher"), absent);
    let hung = Desktop::start(&bus, false, false);
    assert_eq!(next(&mut host, &mut item, "a watcher alone"), absent);
    hung.watcher_state.hangs.store(true, Ordering::Relaxed);
    // The second waits for the answer to the first.
    hung.panel_came();
    hung.panel_came();
    zruntime::block_on(hung.connection.release_name(WATCHER)).expect("let go");
    assert_eq!(next(&mut host, &mut item, "the watcher went"), absent);
    let _next = Desktop::start(&bus, true, false);
    assert_eq!(
        next(&mut host, &mut item, "another with a panel"),
        StatusEvent::Presence(Presence::Shown)
    );
}

/// A watcher takes an icon away as its connection ends, which is all that tells it.
#[test]
fn a_dropped_item_leaves_the_bus() {
    let bus = PrivateBus::start();
    let desktop = Desktop::start(&bus, true, false);
    let (mut host, mut item) = shown(&bus);
    next(&mut host, &mut item, "the panel shows the icon");
    let name = desktop.item().expect("registered");
    let is_there = || {
        zruntime::block_on(async {
            let bus = zbus::fdo::DBusProxy::new(&desktop.connection)
                .await
                .expect("the bus");
            let name = zbus::names::BusName::try_from(name.as_str()).expect("a name");
            bus.name_has_owner(name).await.expect("an answer")
        })
    };
    assert!(is_there());
    drop(item);
    pump_until(&mut host, "its connection ended", || !is_there());
}
