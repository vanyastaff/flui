//! The desktop's service that keeps its session from going idle, on the
//! session bus a harness named.

#![expect(
    clippy::disallowed_types,
    reason = "zbus's `interface` expansion names std's `HashMap` for the dictionaries it serializes"
)]

use std::sync::Arc;

use flui_foundation::sync::CrossThreadMutex;

/// `org.freedesktop.ScreenSaver` on the session bus, as a desktop without a
/// portal has it, until this is dropped.
pub(crate) struct SessionSaver {
    heard: Heard,
    _connection: zbus::Connection,
    /// Runs the connection, so it goes last.
    _runtime: tokio::runtime::Runtime,
}

type Heard = Arc<CrossThreadMutex<Vec<String>>>;

impl SessionSaver {
    /// `None` where the harness has no session bus.
    pub(crate) fn serve() -> Option<Self> {
        std::env::var_os("DBUS_SESSION_BUS_ADDRESS")?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("a runtime for the stand-in");
        let heard = Heard::default();
        let connection = runtime
            .block_on(async {
                zbus::connection::Builder::session()
                    .name("org.freedesktop.ScreenSaver")
                    .serve_at("/org/freedesktop/ScreenSaver", Service(Arc::clone(&heard)))
                    .build()
                    .await
            })
            .expect("the stand-in owns the screen saver's name");
        Some(Self {
            heard,
            _connection: connection,
            _runtime: runtime,
        })
    }

    /// What it was asked for so far, each `Inhibit` with the application it
    /// came from.
    pub(crate) fn heard(&self) -> Vec<String> {
        self.heard.lock().clone()
    }
}

struct Service(Heard);

#[zbus::interface(name = "org.freedesktop.ScreenSaver")]
impl Service {
    fn inhibit(&self, application: String, reason: String) -> u32 {
        assert_ne!(reason, "", "the desktop shows why");
        let mut heard = self.0.lock();
        heard.push(format!("inhibit {application}"));
        u32::try_from(heard.len()).expect("a few requests")
    }

    #[zbus(name = "UnInhibit")]
    fn un_inhibit(&self, cookie: u32) {
        self.0.lock().push(format!("uninhibit {cookie}"));
    }
}
