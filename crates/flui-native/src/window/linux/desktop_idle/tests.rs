//! The request of a session that does not go idle against stand-ins for the
//! desktop's services, on a `dbus-daemon` of the test's own (skipped where none
//! is installed).

#![expect(
    clippy::disallowed_types,
    reason = "zbus's `interface` expansion names std's `HashMap` for the `a{sv}` dictionaries it serializes"
)]

use flui_foundation::testing::capability::Capability;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use flui_foundation::sync::CrossThreadMutex;
use tokio::sync::oneshot;
use zbus::{Connection, OwnedObjectPath, OwnedVariant, interface};

use self::private_bus::PrivateBus;
use super::{CALL_TIMEOUT, keep};

#[path = "../../../../tests/common/private_bus.rs"]
mod private_bus;

const PORTAL: &str = "/org/freedesktop/portal/desktop";
const REQUEST: &str = "/org/freedesktop/portal/desktop/request/1_1/t";
const OTHER_REQUEST: &str = "/org/freedesktop/portal/desktop/request/1_2/t";
const SCREEN_SAVER: &str = "/org/freedesktop/ScreenSaver";
const APPLICATION: &str = "dev.flui.film";

/// What the stand-ins were asked, in order.
#[derive(Debug, Clone, Default)]
struct BusCallLog(Arc<CrossThreadMutex<Vec<String>>>);

impl BusCallLog {
    fn say(&self, said: String) {
        self.0.lock().push(said);
    }

    /// Wait (bounded, 10 s) until exactly `expected` was said.
    async fn until(&self, expected: &[&str]) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while *self.0.lock() != expected {
            let heard = self.0.lock().clone();
            assert!(
                Instant::now() < deadline,
                "heard {heard:?}, not {expected:?}"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

/// A portal whose requests all end with `answer`.
struct Portal {
    bus_call_log: BusCallLog,
    answer: u32,
}

#[interface(name = "org.freedesktop.portal.Inhibit")]
impl Portal {
    /// Its answer comes before it names the request, after one to a request of
    /// somebody else's.
    async fn inhibit(
        &self,
        window: String,
        flags: u32,
        options: BTreeMap<String, OwnedVariant>,
        #[zbus(connection)] connection: &Connection,
    ) -> OwnedObjectPath {
        assert_eq!(window, "");
        let options: Vec<String> = options.into_keys().collect();
        self.bus_call_log
            .say(format!("portal {flags} {}", options.join(",")));
        for (request, answer) in [(OTHER_REQUEST, 1), (REQUEST, self.answer)] {
            let results = BTreeMap::<String, OwnedVariant>::new();
            connection
                .emit_signal(
                    None::<&str>,
                    request,
                    "org.freedesktop.portal.Request",
                    "Response",
                    &(answer, results),
                )
                .await
                .expect("the bus takes the signal");
        }
        OwnedObjectPath::try_from(REQUEST).expect("a valid path")
    }
}

struct PortalRequest(BusCallLog);

#[interface(name = "org.freedesktop.portal.Request")]
impl PortalRequest {
    fn close(&self) {
        self.0.say("close".to_owned());
    }
}

/// A screen saver that takes `thinks` to answer.
struct ScreenSaver {
    bus_call_log: BusCallLog,
    thinks: Duration,
    /// The test's runtime, which times it.
    clock: tokio::runtime::Handle,
}

#[interface(name = "org.freedesktop.ScreenSaver")]
impl ScreenSaver {
    async fn inhibit(&self, application: String, reason: String) -> u32 {
        assert_eq!(reason, super::REASON);
        self.bus_call_log.say(format!("inhibit {application}"));
        // The bus library calls this on a thread of its own, without tokio's clock.
        let thinks = self.thinks;
        let thought = self
            .clock
            .spawn(async move { tokio::time::sleep(thinks).await });
        thought.await.expect("the test outlives the answer");
        7
    }

    #[zbus(name = "UnInhibit")]
    fn un_inhibit(&self, cookie: u32) {
        self.bus_call_log.say(format!("uninhibit {cookie}"));
    }
}

/// A bus and a window's request on it, which `drop` of the sender withdraws.
struct IdleRequest {
    until_dropped: oneshot::Sender<std::convert::Infallible>,
    kept: tokio::task::JoinHandle<zbus::Result<()>>,
}

fn ask(bus: &PrivateBus) -> IdleRequest {
    let (until_dropped, dropped) = oneshot::channel();
    let address = bus.address().to_owned();
    let kept = tokio::spawn(async move {
        let connecting = async {
            zbus::connection::Builder::address(address.as_str())
                .method_timeout(CALL_TIMEOUT)
                .build()
                .await
        };
        keep(connecting, APPLICATION, dropped).await
    });
    IdleRequest {
        until_dropped,
        kept,
    }
}

async fn screen_saver(bus: &PrivateBus, bus_call_log: &BusCallLog) -> Connection {
    screen_saver_that_thinks(bus, bus_call_log, Duration::ZERO).await
}

async fn screen_saver_that_thinks(
    bus: &PrivateBus,
    bus_call_log: &BusCallLog,
    thinks: Duration,
) -> Connection {
    let service = ScreenSaver {
        bus_call_log: bus_call_log.clone(),
        thinks,
        clock: tokio::runtime::Handle::current(),
    };
    zbus::connection::Builder::address(bus.address())
        .name("org.freedesktop.ScreenSaver")
        .serve_at(SCREEN_SAVER, service)
        .build()
        .await
        .expect("the stand-in owns the screen saver's name")
}

async fn portal(bus: &PrivateBus, bus_call_log: &BusCallLog, answer: u32) -> Connection {
    let portal = Portal {
        bus_call_log: bus_call_log.clone(),
        answer,
    };
    zbus::connection::Builder::address(bus.address())
        .name("org.freedesktop.portal.Desktop")
        .serve_at(PORTAL, portal)
        .serve_at(REQUEST, PortalRequest(bus_call_log.clone()))
        .build()
        .await
        .expect("the stand-in owns the portal's name")
}

fn bus() -> Option<PrivateBus> {
    Capability::DbusDaemon.offered(PrivateBus::start())
}

/// The portal takes the request with the flag that keeps the session from
/// idling, and is told as the window lets the screen go.
#[tokio::test]
async fn the_portal_keeps_the_session_busy_until_the_hold_is_dropped() {
    let Some(bus) = bus() else { return };
    let bus_call_log = BusCallLog::default();
    let _screen_saver = screen_saver(&bus, &bus_call_log).await;
    let _portal = portal(&bus, &bus_call_log, 0).await;

    let idle_request = ask(&bus);
    bus_call_log.until(&["portal 8 reason"]).await;
    // Longer than the screen saver would take to be asked, if it were.
    tokio::time::sleep(Duration::from_millis(100)).await;
    drop(idle_request.until_dropped);
    bus_call_log.until(&["portal 8 reason", "close"]).await;
    let ended = idle_request.kept.await.expect("the task ran to its end");
    assert!(ended.is_ok(), "{ended:?}");
}

/// A portal that named the request and then says that nothing carries it out,
/// as one with a broken backend does, leaves the session to the screen saver.
#[tokio::test]
async fn a_portal_that_fails_after_all_hands_over_to_the_screen_saver() {
    let Some(bus) = bus() else { return };
    let bus_call_log = BusCallLog::default();
    let _screen_saver = screen_saver(&bus, &bus_call_log).await;
    let _portal = portal(&bus, &bus_call_log, 2).await;

    let idle_request = ask(&bus);
    bus_call_log
        .until(&["portal 8 reason", "inhibit dev.flui.film"])
        .await;
    drop(idle_request.until_dropped);
    bus_call_log
        .until(&["portal 8 reason", "inhibit dev.flui.film", "uninhibit 7"])
        .await;
    let ended = idle_request.kept.await.expect("the task ran to its end");
    assert!(ended.is_ok(), "{ended:?}");
}

/// A desktop without the portal's interface takes it through the screen
/// saver's, in the application's name.
#[tokio::test]
async fn a_desktop_without_the_portal_is_asked_through_its_screen_saver() {
    let Some(bus) = bus() else { return };
    let bus_call_log = BusCallLog::default();
    let _screen_saver = screen_saver(&bus, &bus_call_log).await;

    let idle_request = ask(&bus);
    bus_call_log.until(&["inhibit dev.flui.film"]).await;
    drop(idle_request.until_dropped);
    bus_call_log
        .until(&["inhibit dev.flui.film", "uninhibit 7"])
        .await;
    let ended = idle_request.kept.await.expect("the task ran to its end");
    assert!(ended.is_ok(), "{ended:?}");
}

/// A hold dropped while its request is still under way waits for the answer and
/// takes back what it names.
#[tokio::test]
async fn a_hold_dropped_before_the_answer_is_taken_back() {
    let Some(bus) = bus() else { return };
    let bus_call_log = BusCallLog::default();
    let _screen_saver =
        screen_saver_that_thinks(&bus, &bus_call_log, Duration::from_millis(200)).await;

    let idle_request = ask(&bus);
    bus_call_log.until(&["inhibit dev.flui.film"]).await;
    drop(idle_request.until_dropped);
    bus_call_log
        .until(&["inhibit dev.flui.film", "uninhibit 7"])
        .await;
    let ended = idle_request.kept.await.expect("the task ran to its end");
    assert!(ended.is_ok(), "{ended:?}");
}

/// A service that leaves the bus takes the request along, and the one that
/// comes in its place is asked anew: the portal's by way of the screen saver.
#[tokio::test]
async fn a_service_that_starts_anew_is_asked_again() {
    let Some(bus) = bus() else { return };
    let bus_call_log = BusCallLog::default();
    let first = portal(&bus, &bus_call_log, 0).await;

    let idle_request = ask(&bus);
    bus_call_log.until(&["portal 8 reason"]).await;
    // The answer reaches the hold before the service goes.
    tokio::time::sleep(Duration::from_millis(100)).await;
    first.close().await.expect("the portal leaves the bus");
    let second = screen_saver(&bus, &bus_call_log).await;
    bus_call_log
        .until(&["portal 8 reason", "inhibit dev.flui.film"])
        .await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    second
        .close()
        .await
        .expect("the screen saver leaves the bus");
    let _third = screen_saver(&bus, &bus_call_log).await;
    bus_call_log
        .until(&[
            "portal 8 reason",
            "inhibit dev.flui.film",
            "inhibit dev.flui.film",
        ])
        .await;
    drop(idle_request.until_dropped);
    let ended = idle_request.kept.await.expect("the task ran to its end");
    assert!(ended.is_ok(), "{ended:?}");
    assert_eq!(
        bus_call_log.0.lock().last().map(String::as_str),
        Some("uninhibit 7")
    );
}

/// A desktop with neither ends the request at once and says why.
#[tokio::test]
async fn a_desktop_without_either_service_refuses() {
    let Some(bus) = bus() else { return };
    let idle_request = ask(&bus);
    let ended = tokio::time::timeout(Duration::from_secs(5), idle_request.kept).await;
    let ended = ended
        .expect("nobody answers for either name")
        .expect("no panic");
    assert!(ended.is_err());
}
