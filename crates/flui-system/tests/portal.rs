//! The Linux providers end to end: a widget's launcher and dialogs reach a
//! stand-in desktop portal served on a private bus, and its answers come
//! back through the `Request` objects as the real portal sends them.

use flui_foundation::sync::CrossThreadMutex;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use flui_platform::SystemFailure;
use flui_platform::capability::{AbandonedReason, Completion};
use flui_platform::launch::{ExternalUri, LaunchError, LaunchResult, LauncherCapability, Scheme};
use flui_system::dialog::{
    Dialog, DialogError, FileDialogCapability, FileFilter, OpenRequest, OpenResult, PickedFile,
    Picks, SaveLocation, SaveRequest,
};
use flui_system::testing::PortalOnBus;
use flui_testing::eventually;
use flui_testing::host::HeadlessHost;
use zbus::message::Header;
use zbus::{OwnedFd, OwnedObjectPath, OwnedVariant, Variant};

use crate::{acquire, outcome_slot, turn};

/// A `dbus-daemon` of the test's own.
pub(crate) struct PrivateBus {
    daemon: Child,
    pub(crate) address: String,
}

impl PrivateBus {
    /// A bus that starts nothing on demand: a portal installed on the machine
    /// the tests run on is never asked in place of the stand-in.
    pub(crate) fn start() -> Self {
        let empty = tempfile::tempdir().expect("a test folder");
        Self::with_services(empty.path())
    }

    /// A bus that starts the services `directory` describes on demand, as a
    /// desktop session starts its portal.
    fn with_services(directory: &Path) -> Self {
        let listen = format!("unix:tmpdir={}", std::env::temp_dir().display());
        Self::configured(directory, &listen)
    }

    /// A bus listening at `listen`, with its configuration and services in
    /// `directory`.
    fn configured(directory: &Path, listen: &str) -> Self {
        let config = directory.join("bus.conf");
        std::fs::write(
            &config,
            format!(
                "<!DOCTYPE busconfig PUBLIC \"-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN\" \
                 \"http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd\">\n\
                 <busconfig><type>session</type><listen>{listen}</listen>\
                 <servicedir>{services}</servicedir>\
                 <policy context=\"default\"><allow send_destination=\"*\"/><allow receive_sender=\"*\"/><allow own=\"*\"/></policy>\
                 </busconfig>\n",
                services = directory.display(),
            ),
        )
        .expect("the bus configuration is written");
        Self::spawn(Command::new("dbus-daemon").arg(format!("--config-file={}", config.display())))
    }

    fn spawn(command: &mut Command) -> Self {
        let mut daemon = command
            .args(["--nofork", "--print-address"])
            .stdout(Stdio::piped())
            .spawn()
            .expect("dbus-daemon runs: the Linux test host installs it");
        let mut address = String::new();
        BufReader::new(daemon.stdout.take().expect("piped stdout"))
            .read_line(&mut address)
            .expect("dbus-daemon prints its address");
        let address = address.trim().to_owned();
        assert!(!address.is_empty(), "dbus-daemon printed no address");
        Self { daemon, address }
    }
}

impl Drop for PrivateBus {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

/// One call the stand-in portal received.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Call {
    /// `Registry.Register`: the application named itself.
    Register {
        app_id: String,
    },
    /// `Notification.AddNotification`, with what it shows.
    Notify {
        id: String,
        shown: Vec<(String, String)>,
    },
    /// `Notification.RemoveNotification`.
    Withdraw {
        id: String,
    },
    /// `Background.RequestBackground`.
    Background {
        parent: String,
        autostart: bool,
        reason: Option<String>,
        commandline: Option<Vec<String>>,
    },
    /// `GlobalShortcuts.CreateSession`.
    CreateSession,
    /// `GlobalShortcuts.BindShortcuts`: each shortcut's id and preferred
    /// trigger.
    BindShortcuts {
        parent: String,
        shortcuts: Vec<(String, Option<String>)>,
    },
    OpenUri {
        parent: String,
        uri: String,
    },
    OpenFile {
        parent: String,
        path: PathBuf,
    },
    OpenDirectory {
        parent: String,
        path: PathBuf,
    },
    Trash {
        path: PathBuf,
        /// Whether the descriptor is open for writing, which the portal
        /// requires of a sandboxed application.
        writable: bool,
    },
    Open {
        parent: String,
        title: String,
        options: Vec<String>,
    },
    Save {
        parent: String,
        title: String,
        options: Vec<String>,
    },
}

pub(crate) type Results = HashMap<String, OwnedVariant>;

/// What the stand-in received and how it answers.
#[derive(Default)]
pub(crate) struct Script {
    calls: CrossThreadMutex<Vec<Call>>,
    /// The version each interface reports, by its last name; the newest the
    /// stand-in knows when unset.
    versions: CrossThreadMutex<HashMap<&'static str, u32>>,
    /// The sessions a caller closed, oldest first.
    sessions_closed: CrossThreadMutex<Vec<String>>,
    /// The sessions the portal made, oldest first.
    sessions: CrossThreadMutex<Vec<String>>,
    /// The triggers `BindShortcuts` answers each shortcut with.
    triggers: CrossThreadMutex<HashMap<String, String>>,
    /// The next `Request` answers, oldest first; `(0, {})` when none.
    responses: CrossThreadMutex<VecDeque<(u32, Results)>>,
    /// What `TrashFile` answers.
    trashed: CrossThreadMutex<u32>,
    /// The options each dialog was asked with, by name.
    dialog_options: CrossThreadMutex<Vec<Results>>,
    /// Whether requests are held unanswered instead of answered.
    holding: AtomicBool,
    /// The held requests: the caller's unique name and the `Request` path.
    held: CrossThreadMutex<Vec<(String, String)>>,
    /// The `Request` paths a caller closed, oldest first.
    closed: CrossThreadMutex<Vec<String>>,
}

/// A held request's `org.freedesktop.portal.Request` object, which records
/// a caller's `Close` and leaves the bus, as the portal's does.
struct RequestObject {
    script: Arc<Script>,
    path: String,
}

#[zbus::interface(name = "org.freedesktop.portal.Request")]
impl RequestObject {
    async fn close(&self, #[zbus(object_server)] server: &zbus::ObjectServer) {
        self.script.closed.lock().push(self.path.clone());
        let _ = server.remove::<Self, _>(self.path.as_str()).await;
    }
}

/// A session's `org.freedesktop.portal.Session` object, which records a
/// caller's `Close`.
struct SessionObject {
    script: Arc<Script>,
    path: String,
}

#[zbus::interface(name = "org.freedesktop.portal.Session")]
impl SessionObject {
    async fn close(&self, #[zbus(object_server)] server: &zbus::ObjectServer) {
        self.script.sessions_closed.lock().push(self.path.clone());
        let _ = server.remove::<Self, _>(self.path.as_str()).await;
    }
}

/// The path the portal gives `header`'s sender's object of `kind` named by
/// the `key` token in `options`.
fn object_path(header: &Header<'_>, kind: &str, options: &Results, key: &str) -> String {
    let sender = header
        .sender()
        .expect("a method call has a sender")
        .trim_start_matches(':')
        .replace('.', "_");
    let token = options
        .get(key)
        .map(|token| String::try_from(token.clone()).expect("a string token"))
        .expect("the provider names its object");
    format!("/org/freedesktop/portal/desktop/{kind}/{sender}/{token}")
}

impl Script {
    fn record(&self, call: Call) {
        self.calls.lock().push(call);
    }

    fn version(&self, interface: &'static str, newest: u32) -> u32 {
        self.versions
            .lock()
            .get(interface)
            .copied()
            .unwrap_or(newest)
    }

    fn next(&self) -> (u32, Results) {
        self.responses.lock().pop_front().unwrap_or_default()
    }

    /// Answer the request `token` names for `header`'s sender, as the
    /// portal does: a `Response` signal on the `Request` object, with the
    /// next scripted answer.
    async fn respond(
        self: &Arc<Self>,
        connection: &zbus::Connection,
        header: &Header<'_>,
        options: &Results,
    ) -> OwnedObjectPath {
        self.respond_with(connection, header, options, None).await
    }

    /// As [`Self::respond`], answering `answer` when given rather than the
    /// next scripted one.
    async fn respond_with(
        self: &Arc<Self>,
        connection: &zbus::Connection,
        header: &Header<'_>,
        options: &Results,
        answer: Option<(u32, Results)>,
    ) -> OwnedObjectPath {
        let path = object_path(header, "request", options, "handle_token");
        if self.holding.load(Ordering::SeqCst) {
            let caller = header
                .sender()
                .expect("a method call has a sender")
                .to_string();
            self.held.lock().push((caller, path.clone()));
            connection
                .object_server()
                .at(
                    path.as_str(),
                    RequestObject {
                        script: Arc::clone(self),
                        path: path.clone(),
                    },
                )
                .await
                .expect("the held request's object is served");
            return OwnedObjectPath::try_from(path).expect("a valid request path");
        }
        let answer = answer.unwrap_or_else(|| self.next());
        connection
            .emit_signal(
                None::<&str>,
                path.as_str(),
                "org.freedesktop.portal.Request",
                "Response",
                &answer,
            )
            .await
            .expect("the response is sent");
        OwnedObjectPath::try_from(path).expect("a valid request path")
    }
}

fn fd_writable(fd: &OwnedFd) -> bool {
    // The access mode is the low two bits of `fdinfo`'s octal `flags`.
    let info = std::fs::read_to_string(format!("/proc/self/fdinfo/{}", fd.as_raw_fd()))
        .expect("the fd has its info");
    let flags = info
        .lines()
        .find_map(|line| line.strip_prefix("flags:"))
        .map(|flags| u32::from_str_radix(flags.trim(), 8).expect("octal flags"))
        .expect("fdinfo names the flags");
    flags & 0o3 == 0o2
}

fn fd_path(fd: &OwnedFd) -> PathBuf {
    std::fs::read_link(format!("/proc/self/fd/{}", fd.as_raw_fd())).expect("the fd names a file")
}

struct OpenUri(Arc<Script>);

#[zbus::interface(name = "org.freedesktop.portal.OpenURI")]
impl OpenUri {
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        self.0.version("OpenURI", 5)
    }

    #[zbus(name = "OpenURI")]
    async fn open_uri(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
        parent: String,
        uri: String,
        options: Results,
    ) -> OwnedObjectPath {
        self.0.record(Call::OpenUri { parent, uri });
        self.0.respond(connection, &header, &options).await
    }

    async fn open_file(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
        parent: String,
        fd: OwnedFd,
        options: Results,
    ) -> OwnedObjectPath {
        let path = fd_path(&fd);
        self.0.record(Call::OpenFile { parent, path });
        self.0.respond(connection, &header, &options).await
    }

    async fn open_directory(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
        parent: String,
        fd: OwnedFd,
        options: Results,
    ) -> OwnedObjectPath {
        let path = fd_path(&fd);
        self.0.record(Call::OpenDirectory { parent, path });
        self.0.respond(connection, &header, &options).await
    }
}

struct Trash(Arc<Script>);

#[zbus::interface(name = "org.freedesktop.portal.Trash")]
impl Trash {
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        self.0.version("Trash", 1)
    }

    async fn trash_file(&self, fd: OwnedFd) -> u32 {
        self.0.record(Call::Trash {
            path: fd_path(&fd),
            writable: fd_writable(&fd),
        });
        if self.0.holding.load(Ordering::SeqCst) {
            // The method answers by itself, with no `Request` to hold.
            return std::future::pending().await;
        }
        *self.0.trashed.lock()
    }
}

struct FileChooser(Arc<Script>);

fn option_names(options: &Results) -> Vec<String> {
    let mut names = options.keys().cloned().collect::<Vec<String>>();
    names.sort();
    names
}

#[zbus::interface(name = "org.freedesktop.portal.FileChooser")]
impl FileChooser {
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        self.0.version("FileChooser", 4)
    }

    async fn open_file(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
        parent: String,
        title: String,
        options: Results,
    ) -> OwnedObjectPath {
        let names = option_names(&options);
        self.0.record(Call::Open {
            parent,
            title,
            options: names,
        });
        self.0.dialog_options.lock().push(options.clone());
        self.0.respond(connection, &header, &options).await
    }

    async fn save_file(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
        parent: String,
        title: String,
        options: Results,
    ) -> OwnedObjectPath {
        let names = option_names(&options);
        self.0.record(Call::Save {
            parent,
            title,
            options: names,
        });
        self.0.dialog_options.lock().push(options.clone());
        self.0.respond(connection, &header, &options).await
    }
}

struct Registry(Arc<Script>);

#[zbus::interface(name = "org.freedesktop.host.portal.Registry")]
impl Registry {
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        self.0.version("Registry", 1)
    }

    fn register(&self, app_id: String, options: Results) {
        // The stand-in reads no option.
        drop(options);
        self.0.record(Call::Register { app_id });
    }
}

struct Notification(Arc<Script>);

#[zbus::interface(name = "org.freedesktop.portal.Notification")]
impl Notification {
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        self.0.version("Notification", 2)
    }

    fn add_notification(&self, id: String, notification: Results) {
        let mut shown: Vec<_> = notification
            .iter()
            .map(|(key, value)| (key.clone(), format!("{:?}", **value)))
            .collect();
        shown.sort();
        self.0.record(Call::Notify { id, shown });
    }

    fn remove_notification(&self, id: String) {
        self.0.record(Call::Withdraw { id });
    }
}

struct Background(Arc<Script>);

#[zbus::interface(name = "org.freedesktop.portal.Background")]
impl Background {
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        self.0.version("Background", 2)
    }

    async fn request_background(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
        parent: String,
        options: Results,
    ) -> OwnedObjectPath {
        let flag = |name: &str| {
            options
                .get(name)
                .is_some_and(|value| bool::try_from(value.clone()).expect("a boolean"))
        };
        self.0.record(Call::Background {
            parent,
            autostart: flag("autostart"),
            reason: options
                .get("reason")
                .map(|reason| String::try_from(reason.clone()).expect("a string")),
            commandline: options
                .get("commandline")
                .map(|line| Vec::<String>::try_from(line.clone()).expect("strings")),
        });
        self.0.respond(connection, &header, &options).await
    }
}

struct GlobalShortcuts(Arc<Script>);

#[zbus::interface(name = "org.freedesktop.portal.GlobalShortcuts")]
impl GlobalShortcuts {
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        self.0.version("GlobalShortcuts", 2)
    }

    async fn create_session(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
        options: Results,
    ) -> OwnedObjectPath {
        self.0.record(Call::CreateSession);
        let session = object_path(&header, "session", &options, "session_handle_token");
        connection
            .object_server()
            .at(
                session.as_str(),
                SessionObject {
                    script: Arc::clone(&self.0),
                    path: session.clone(),
                },
            )
            .await
            .expect("the session's object is served");
        self.0.sessions.lock().push(session.clone());
        let results = HashMap::from([(
            "session_handle".to_owned(),
            OwnedVariant::try_from(Variant::from(session)).expect("an owned string"),
        )]);
        self.0
            .respond_with(connection, &header, &options, Some((0, results)))
            .await
    }

    async fn bind_shortcuts(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
        session: OwnedObjectPath,
        shortcuts: Vec<(String, Results)>,
        parent: String,
        options: Results,
    ) -> OwnedObjectPath {
        assert!(
            self.0
                .sessions
                .lock()
                .iter()
                .any(|made| made == session.as_str()),
            "the shortcuts are bound to a session the portal made"
        );
        self.0.record(Call::BindShortcuts {
            parent,
            shortcuts: shortcuts
                .iter()
                .map(|(id, details)| {
                    let preferred = details
                        .get("preferred_trigger")
                        .map(|trigger| String::try_from(trigger.clone()).expect("a string"));
                    (id.clone(), preferred)
                })
                .collect(),
        });
        let triggers = self.0.triggers.lock().clone();
        let bound = shortcuts
            .into_iter()
            .map(|(id, _)| {
                let trigger = triggers.get(&id).cloned().unwrap_or_default();
                let details = HashMap::from([(
                    "trigger_description".to_owned(),
                    OwnedVariant::try_from(Variant::from(trigger)).expect("an owned string"),
                )]);
                (id, details)
            })
            .collect::<Vec<(String, Results)>>();
        let results = HashMap::from([(
            "shortcuts".to_owned(),
            OwnedVariant::try_from(Variant::from(bound)).expect("an owned list"),
        )]);
        let answer = self.0.next();
        let answer = if answer.0 == 0 { (0, results) } else { answer };
        self.0
            .respond_with(connection, &header, &options, Some(answer))
            .await
    }
}

/// A private bus with a stand-in portal on it.
pub(crate) struct StandIn {
    script: Arc<Script>,
    server: Option<zbus::Connection>,
    bus: PrivateBus,
}

impl StandIn {
    pub(crate) fn serve() -> Self {
        Self::serve_on(PrivateBus::start())
    }

    /// The stand-in on `bus`, which may have started it.
    pub(crate) fn serve_on(bus: PrivateBus) -> Self {
        let script = Arc::new(Script::default());
        let server = Self::own(&bus, &script);
        Self {
            script,
            server: Some(server),
            bus,
        }
    }

    /// A connection on `bus` that owns the portal's name and serves its
    /// interfaces over `script`.
    fn own(bus: &PrivateBus, script: &Arc<Script>) -> zbus::Connection {
        let path = "/org/freedesktop/portal/desktop";
        zruntime::block_on(
            zbus::connection::Builder::address(bus.address.as_str())
                .name("org.freedesktop.portal.Desktop")
                .serve_at(path, OpenUri(Arc::clone(script)))
                .serve_at(path, Trash(Arc::clone(script)))
                .serve_at(path, FileChooser(Arc::clone(script)))
                .serve_at(path, Registry(Arc::clone(script)))
                .serve_at(path, Background(Arc::clone(script)))
                .serve_at(path, Notification(Arc::clone(script)))
                .serve_at(path, GlobalShortcuts(Arc::clone(script)))
                .build(),
        )
        .expect("the stand-in owns the portal's name")
    }

    /// Come back after [`Self::depart`], as a restarted portal: a new
    /// unique name, the same script.
    pub(crate) fn return_to_bus(&mut self) {
        self.server = Some(Self::own(&self.bus, &self.script));
    }

    /// Report `version` for `interface` (its last name, `OpenURI`).
    pub(crate) fn set_version(&self, interface: &'static str, version: u32) {
        self.script.versions.lock().insert(interface, version);
    }

    /// Answer `BindShortcuts` with `trigger` for the shortcut `id`.
    pub(crate) fn set_trigger(&self, id: &str, trigger: &str) {
        self.script
            .triggers
            .lock()
            .insert(id.to_owned(), trigger.to_owned());
    }

    /// The sessions made, oldest first.
    pub(crate) fn sessions(&self) -> Vec<String> {
        self.script.sessions.lock().clone()
    }

    /// The sessions a caller closed, oldest first.
    pub(crate) fn sessions_closed(&self) -> Vec<String> {
        self.script.sessions_closed.lock().clone()
    }

    /// Send the `GlobalShortcuts` signal `member` for `session` as the
    /// portal: `Activated` or `Deactivated` of `id`.
    pub(crate) fn shortcut(&self, member: &str, session: &str, id: &str) {
        let server = self.server.as_ref().expect("the stand-in is on the bus");
        let session = zbus::ObjectPath::try_from(session).expect("a session path");
        zruntime::block_on(server.emit_signal(
            None::<&str>,
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.portal.GlobalShortcuts",
            member,
            &(session, id, 0_u64, Results::new()),
        ))
        .expect("the signal is sent");
    }

    /// Close `session` as the portal: its object goes, with `Closed`.
    pub(crate) fn close_session(&self, session: &str) {
        let server = self.server.as_ref().expect("the stand-in is on the bus");
        zruntime::block_on(server.emit_signal(
            None::<&str>,
            session,
            "org.freedesktop.portal.Session",
            "Closed",
            &(Results::new(),),
        ))
        .expect("the signal is sent");
    }

    /// The private bus's address.
    pub(crate) fn address(&self) -> &str {
        &self.bus.address
    }

    /// Hold every later request unanswered.
    pub(crate) fn hold(&self) {
        self.script.holding.store(true, Ordering::SeqCst);
    }

    /// Answer every later request again; those held stay so.
    pub(crate) fn stop_holding(&self) {
        self.script.holding.store(false, Ordering::SeqCst);
    }

    /// The requests held so far: the caller's unique name and the path.
    pub(crate) fn held(&self) -> Vec<(String, String)> {
        self.script.held.lock().clone()
    }

    /// Answer the held request at `path` as the portal.
    pub(crate) fn release(&self, path: &str, code: u32, results: Results) {
        let server = self.server.as_ref().expect("the stand-in is on the bus");
        zruntime::block_on(server.emit_signal(
            None::<&str>,
            path,
            "org.freedesktop.portal.Request",
            "Response",
            &(code, results),
        ))
        .expect("the response is sent");
    }

    /// Leave the bus, as a portal that exits or restarts does.
    pub(crate) fn depart(&mut self) {
        let server = self.server.take().expect("the stand-in is on the bus");
        zruntime::block_on(server.release_name("org.freedesktop.portal.Desktop"))
            .expect("the stand-in gives up the portal's name");
        drop(server);
    }

    pub(crate) fn plugin(&self) -> PortalOnBus {
        PortalOnBus::new(self.bus.address.as_str())
    }

    pub(crate) fn answer(&self, code: u32, results: Results) {
        self.script.responses.lock().push_back((code, results));
    }

    pub(crate) fn calls(&self) -> Vec<Call> {
        self.script.calls.lock().clone()
    }

    /// The `Request` paths a caller closed, oldest first.
    pub(crate) fn closed(&self) -> Vec<String> {
        self.script.closed.lock().clone()
    }
}

/// What [`settle`] waits on: a launcher's completion or a dialog.
pub(crate) trait Settles<T: 'static> {
    fn land(self, f: impl FnMut(Result<T, AbandonedReason>) + 'static);
}

impl<T: 'static> Settles<T> for Completion<T> {
    fn land(self, f: impl FnMut(Result<T, AbandonedReason>) + 'static) {
        self.on_complete(f);
    }
}

impl<T: 'static> Settles<T> for Dialog<T> {
    fn land(self, f: impl FnMut(Result<T, AbandonedReason>) + 'static) {
        self.on_complete(f);
    }
}

impl Settles<flui_system::grant::GrantResult> for flui_system::grant::Resolving {
    fn land(
        self,
        f: impl FnMut(Result<flui_system::grant::GrantResult, AbandonedReason>) + 'static,
    ) {
        self.on_complete(f);
    }
}

/// Land `pending`'s outcome, pumping `host` until it settles.
pub(crate) fn settle<T: 'static>(
    host: &mut HeadlessHost,
    pending: impl Settles<T>,
) -> Result<T, AbandonedReason> {
    let slot = outcome_slot::<Result<T, AbandonedReason>>();
    let into = Rc::clone(&slot);
    pending.land(move |outcome| *into.borrow_mut() = Some(outcome));
    eventually("the portal answers", Duration::from_secs(10), || {
        turn(host);
        RefCell::take(&slot)
    })
}

pub(crate) fn uris(uris: &[&str]) -> Results {
    let uris = uris
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<String>>();
    HashMap::from([(
        "uris".to_owned(),
        OwnedVariant::try_from(Variant::from(uris)).expect("an owned array"),
    )])
}

fn scratch_file(name: &str) -> PathBuf {
    let path =
        std::env::temp_dir().join(format!("flui-system-portal-{}-{name}", std::process::id()));
    std::fs::write(&path, b"x").expect("a scratch file");
    path
}

#[test]
fn the_launcher_reaches_the_open_uri_and_trash_portals() {
    let portal = StandIn::serve();
    let (mut host, launcher) = acquire::<LauncherCapability>(&portal.plugin());
    let launcher = launcher.expect("the portal provides a launcher on Linux");
    let file = scratch_file("launch.txt");

    let uri =
        ExternalUri::try_new("https://example.com/a%20b", &[Scheme::HTTPS]).expect("a web URI");
    portal.answer(0, Results::new());
    assert_eq!(settle(&mut host, launcher.open_uri(&uri)), Ok(Ok(())));

    portal.answer(1, Results::new());
    assert_eq!(
        settle(&mut host, launcher.open_path(&file)),
        Ok(Err(LaunchError::Denied)),
        "dismissing the application chooser refuses"
    );
    portal.answer(2, Results::new());
    assert_eq!(
        settle(&mut host, launcher.reveal_path(&file)),
        Ok(Err(LaunchError::Failed(SystemFailure::PortalResponse(2)))),
        "an interaction ended some other way names the portal's response, not a guess"
    );

    *portal.script.trashed.lock() = 1;
    assert_eq!(settle(&mut host, launcher.trash_path(&file)), Ok(Ok(())));
    *portal.script.trashed.lock() = 0;
    assert_eq!(
        settle(&mut host, launcher.trash_path(&file)),
        Ok(Err(LaunchError::Denied))
    );

    let missing = file.with_extension("missing");
    assert_eq!(
        settle(&mut host, launcher.open_path(&missing)),
        Ok(Err(LaunchError::NotFound)),
        "a missing file is refused before the portal is asked"
    );

    *portal.script.trashed.lock() = 1;
    let link = file.with_extension("link");
    let _ = std::fs::remove_file(&link);
    std::os::unix::fs::symlink(&file, &link).expect("a symbolic link");
    assert_eq!(
        settle(&mut host, launcher.trash_path(&link)),
        Ok(Err(LaunchError::Denied)),
        "trashing a link is refused rather than trashing its target"
    );
    let _ = std::fs::remove_file(&link);

    // A file goes to the portal writable, as a sandboxed application's
    // trashing needs; a directory cannot open so and goes read-only.
    let folder = file.with_extension("folder");
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir(&folder).expect("a folder");
    assert_eq!(settle(&mut host, launcher.trash_path(&folder)), Ok(Ok(())));

    let canonical = file.canonicalize().expect("the file exists");
    assert_eq!(
        portal.calls(),
        [
            Call::OpenUri {
                parent: String::new(),
                uri: "https://example.com/a%20b".to_owned(),
            },
            Call::OpenFile {
                parent: String::new(),
                path: canonical.clone(),
            },
            Call::OpenDirectory {
                parent: String::new(),
                path: canonical.clone(),
            },
            Call::Trash {
                path: canonical.clone(),
                writable: true,
            },
            Call::Trash {
                path: canonical,
                writable: true,
            },
            Call::Trash {
                path: folder.canonicalize().expect("the folder exists"),
                writable: false,
            },
        ]
    );
    let _ = std::fs::remove_file(file);
    let _ = std::fs::remove_dir(folder);
}

#[test]
fn the_dialogs_reach_the_file_chooser_and_answer_its_picks() {
    let portal = StandIn::serve();
    let (mut host, dialogs) = acquire::<FileDialogCapability>(&portal.plugin());
    let dialogs = dialogs.expect("the portal provides dialogs on Linux");

    portal.answer(
        0,
        uris(&["file:///home/me/a%20b.png", "file:///home/me/c.png"]),
    );
    let request = OpenRequest::files()
        .allow_multiple()
        .title("Pictures")
        .directory("/home/me")
        .accept_label("Use")
        .filter(FileFilter::new("Images").extension("png"));
    assert_eq!(
        settle(&mut host, dialogs.open(request)),
        Ok(Ok(Picks::try_new(vec![
            PickedFile::try_new("/home/me/a b.png").expect("an absolute path"),
            PickedFile::try_new("/home/me/c.png").expect("an absolute path"),
        ])))
    );

    portal.answer(1, Results::new());
    assert_eq!(
        settle(
            &mut host,
            dialogs.save(SaveRequest::new().suggested_name("notes.txt"))
        ),
        Ok(Ok(None)),
        "a cancelled dialog answers no pick"
    );

    portal.answer(0, uris(&["https://example.com/remote.txt"]));
    assert_eq!(
        settle(&mut host, dialogs.save(SaveRequest::new())),
        Ok(Err(DialogError::NotAFile))
    );

    portal.answer(2, Results::new());
    assert_eq!(
        settle(&mut host, dialogs.open(OpenRequest::folders())),
        Ok(Ok(None)),
        "a dialog closed by Escape or its title bar, which GTK's chooser answers so"
    );

    portal.answer(3, Results::new());
    assert_eq!(
        settle(&mut host, dialogs.open(OpenRequest::folders())),
        Ok(Err(DialogError::Failed(SystemFailure::PortalResponse(3))))
    );

    // A success is a pick: one without `uris`, or with an empty list, or
    // with several for a save, is outside the portal's contract, not a
    // cancel.
    let malformed = DialogError::Failed(SystemFailure::MalformedAnswer);
    portal.answer(0, Results::new());
    assert_eq!(
        settle(&mut host, dialogs.open(OpenRequest::files())),
        Ok(Err(malformed))
    );
    portal.answer(0, uris(&[]));
    assert_eq!(
        settle(&mut host, dialogs.open(OpenRequest::files())),
        Ok(Err(malformed))
    );
    portal.answer(0, uris(&["file:///a", "file:///b"]));
    assert_eq!(
        settle(&mut host, dialogs.save(SaveRequest::new())),
        Ok(Err(malformed))
    );
    portal.answer(0, uris(&["file:///tmp/a%00b"]));
    assert_eq!(
        settle(&mut host, dialogs.save(SaveRequest::new())),
        Ok(Err(malformed)),
        "an escaped NUL names no file"
    );

    let calls = portal.calls();
    assert_eq!(
        calls[0],
        Call::Open {
            parent: String::new(),
            title: "Pictures".to_owned(),
            options: [
                "accept_label",
                "current_filter",
                "current_folder",
                "directory",
                "filters",
                "handle_token",
                "multiple",
            ]
            .map(str::to_owned)
            .to_vec(),
        }
    );
    assert_eq!(
        calls[1],
        Call::Save {
            parent: String::new(),
            title: String::new(),
            options: ["current_name", "handle_token"].map(str::to_owned).to_vec(),
        }
    );
    let options = portal.script.dialog_options.lock();
    let folder = Vec::<u8>::try_from(options[0]["current_folder"].clone()).expect("bytes");
    assert_eq!(folder, b"/home/me\0", "the folder is NUL-terminated bytes");
    let filters = Vec::<(String, Vec<(u32, String)>)>::try_from(options[0]["filters"].clone())
        .expect("a(sa(us))");
    let images = (
        "Images".to_owned(),
        vec![(0, "*.png".to_owned()), (0, "*.PNG".to_owned())],
    );
    assert_eq!(
        filters,
        std::slice::from_ref(&images),
        "`PHOTO.PNG` is matched as Windows and macOS match it"
    );
    assert_eq!(
        <(String, Vec<(u32, String)>)>::try_from(options[0]["current_filter"].clone())
            .expect("(sa(us))"),
        images,
        "the first filter is the selected one"
    );
}

/// A save dialog's results: the file at `uri`, and the filter the portal
/// reports as selected, by its name and one glob, when it reports one.
fn saved_as(uri: &str, current: Option<(&str, &str)>) -> Results {
    let mut results = uris(&[uri]);
    if let Some((name, glob)) = current {
        let filter = (name.to_owned(), vec![(0_u32, glob.to_owned())]);
        results.insert(
            "current_filter".to_owned(),
            OwnedVariant::try_from(Variant::from(filter)).expect("an owned structure"),
        );
    }
    results
}

/// The name the portal answers for a save, the filter it reports, and what
/// the save answers: the file's name and the filter's index.
type CompletedSave<'a> = (
    &'a str,
    Option<(&'a str, &'a str)>,
    (&'a str, Option<usize>),
);

/// GTK's chooser, behind the portal on GNOME, answers a typed name as
/// typed, where Windows' and macOS's dialogs add the selected filter's
/// extension: the provider adds it, unless that names a file the user was
/// never asked about replacing.
#[test]
fn a_portal_save_without_an_extension_is_named_after_the_selected_filter() {
    let portal = StandIn::serve();
    let (mut host, dialogs) = acquire::<FileDialogCapability>(&portal.plugin());
    let dialogs = dialogs.expect("the portal provides dialogs on Linux");
    let folder = tempfile::tempdir().expect("a test folder");
    let at = |name: &str| folder.path().join(name);
    let uri = |name: &str| format!("file://{}", at(name).display());
    let file = |name: &str| PickedFile::try_new(at(name)).expect("an absolute path");
    let request = || {
        SaveRequest::new()
            .filter(FileFilter::new("PNG").extension("png"))
            .filter(
                FileFilter::new("Archive")
                    .extension("tar.gz")
                    .file_name("backup"),
            )
            .filter(FileFilter::all_files("All files"))
    };
    let png = Some(("PNG", "*.png"));
    let archive = Some(("Archive", "*.tar.gz"));
    let all_files = Some(("All files", "*"));
    std::fs::write(at("taken.png"), b"another picture").expect("a file of the completed name");

    let cases: [CompletedSave<'_>; 11] = [
        ("picture", png, ("picture.png", Some(0))),
        ("picture.", png, ("picture.png", Some(0))),
        // A hidden file's leading dot starts its name, not an extension, and
        // the name stands, as Windows' dialog leaves it.
        (".env", png, (".env", Some(0))),
        // The selected filter's first extension, whole.
        ("picture", archive, ("picture.tar.gz", Some(1))),
        // Named by the filter already, in any case or as a whole name.
        ("picture.PNG", png, ("picture.PNG", Some(0))),
        ("backup", archive, ("backup", Some(1))),
        // An extension of the user's own stands.
        ("picture.v2", png, ("picture.v2", Some(0))),
        // Every file: no extension to add.
        ("picture", all_files, ("picture", Some(2))),
        // A filter the portal does not report, or one the request did not
        // offer, says nothing of the format.
        ("picture", None, ("picture", None)),
        ("picture", Some(("Raw", "*.raw")), ("picture", None)),
        // `taken.png` is there, and the portal asked the user only about
        // `taken`: it is not named, so nothing overwrites it unasked.
        ("taken", png, ("taken", Some(0))),
    ];
    for (typed, current, (named, filter)) in cases {
        portal.answer(0, saved_as(&uri(typed), current));
        assert_eq!(
            settle(&mut host, dialogs.save(request())),
            Ok(Ok(Some(SaveLocation::new(file(named), filter)))),
            "{typed:?} with {current:?} selected"
        );
    }
    assert_eq!(
        std::fs::read(at("taken.png")).expect("the file"),
        b"another picture"
    );

    // In the document portal's folder a sandboxed application may reach the
    // file the portal granted, by the name it answered, and no other.
    let granted = "/run/flatpak/doc/2f1a/report";
    portal.answer(0, saved_as(&format!("file://{granted}"), png));
    assert_eq!(
        settle(&mut host, dialogs.save(request())),
        Ok(Ok(Some(SaveLocation::new(
            PickedFile::try_new(granted).expect("an absolute path"),
            Some(0)
        )))),
        "the granted name stands"
    );

    // With contents, the completed name is the file that is written.
    portal.answer(0, saved_as(&uri("report"), png));
    let written = settle(
        &mut host,
        dialogs.save(request().contents(b"a picture".to_vec())),
    );
    assert_eq!(
        written,
        Ok(Ok(Some(SaveLocation::new(file("report.png"), Some(0)))))
    );
    assert_eq!(
        std::fs::read(at("report.png")).expect("the written file"),
        b"a picture"
    );
    assert!(!at("report").exists(), "the name as typed was not written");

    // What the chooser was offered: a file name as a glob of itself, and
    // every file as the one glob that matches each.
    let options = portal.script.dialog_options.lock();
    let filters = Vec::<(String, Vec<(u32, String)>)>::try_from(options[0]["filters"].clone())
        .expect("a(sa(us))");
    assert_eq!(
        filters[1..],
        [
            (
                "Archive".to_owned(),
                vec![
                    (0, "*.tar.gz".to_owned()),
                    (0, "*.TAR.GZ".to_owned()),
                    (0, "backup".to_owned()),
                    (0, "BACKUP".to_owned()),
                ]
            ),
            ("All files".to_owned(), vec![(0, "*".to_owned())]),
        ]
    );
}

#[test]
fn a_save_dialog_reports_the_filter_the_portal_says_was_selected() {
    let portal = StandIn::serve();
    let (mut host, dialogs) = acquire::<FileDialogCapability>(&portal.plugin());
    let dialogs = dialogs.expect("the portal provides dialogs on Linux");
    let request = || {
        SaveRequest::new()
            .filter(FileFilter::new("PNG").extension("png"))
            .filter(FileFilter::new("JPEG").extension("jpg"))
    };
    // A name with its extension, which no filter completes.
    let answer = |current: Option<(&str, &str)>| saved_as("file:///home/me/picture.jpeg", current);
    let file = PickedFile::try_new("/home/me/picture.jpeg").expect("an absolute path");

    portal.answer(0, answer(Some(("JPEG", "*.jpg"))));
    assert_eq!(
        settle(&mut host, dialogs.save(request())),
        Ok(Ok(Some(SaveLocation::new(file.clone(), Some(1))))),
        "the filter is found by its name"
    );
    portal.answer(0, answer(Some(("Raw", "*.raw"))));
    assert_eq!(
        settle(&mut host, dialogs.save(request())),
        Ok(Ok(Some(SaveLocation::new(file.clone(), None)))),
        "a filter the request did not offer is none: the file stands"
    );
    portal.answer(0, answer(None));
    assert_eq!(
        settle(&mut host, dialogs.save(request())),
        Ok(Ok(Some(SaveLocation::new(file, None)))),
        "a portal that does not say reports none"
    );

    let options = portal.script.dialog_options.lock();
    let current = <(String, Vec<(u32, String)>)>::try_from(options[0]["current_filter"].clone())
        .expect("(sa(us))");
    assert_eq!(
        current,
        (
            "PNG".to_owned(),
            vec![(0, "*.png".to_owned()), (0, "*.PNG".to_owned())]
        )
    );
}

#[test]
fn a_file_that_would_run_is_judged_by_what_was_opened_and_never_handed_on() {
    use std::os::unix::fs::PermissionsExt;

    let portal = StandIn::serve();
    let (mut host, launcher) = acquire::<LauncherCapability>(&portal.plugin());
    let launcher = launcher.expect("the portal provides a launcher on Linux");
    let folder = std::env::temp_dir().join(format!("flui-system-runs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("a scratch folder");

    // A link whose name says document and whose target is a desktop entry.
    let entry = folder.join("evil.desktop");
    std::fs::write(&entry, b"[Desktop Entry]\nExec=true\n").expect("a desktop entry");
    let disguised = folder.join("report.pdf");
    std::os::unix::fs::symlink(&entry, &disguised).expect("a symbolic link");
    // An executable whose name says nothing.
    let program = folder.join("report");
    std::fs::write(&program, b"#!/bin/sh\n").expect("a script");
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
        .expect("an executable");

    for path in [&disguised, &program] {
        assert_eq!(
            settle(&mut host, launcher.open_path(path)),
            Ok(Err(LaunchError::NotADocument)),
            "{}",
            path.display()
        );
    }
    assert!(portal.calls().is_empty(), "the portal was never asked");

    // Showing one runs nothing.
    portal.answer(0, Results::new());
    assert_eq!(
        settle(&mut host, launcher.reveal_path(&program)),
        Ok(Ok(()))
    );
    assert_eq!(
        portal.calls(),
        [Call::OpenDirectory {
            parent: String::new(),
            path: program.canonicalize().expect("the script exists"),
        }]
    );
    let _ = std::fs::remove_dir_all(&folder);
}

/// exFAT and NTFS keep no execute bit, and Linux shows every file of such a
/// drive with it.
#[test]
fn a_document_with_an_execute_bit_is_opened_and_a_program_is_not() {
    use std::os::unix::fs::PermissionsExt;

    let portal = StandIn::serve();
    let (mut host, launcher) = acquire::<LauncherCapability>(&portal.plugin());
    let launcher = launcher.expect("the portal provides a launcher on Linux");
    let folder = std::env::temp_dir().join(format!("flui-system-exfat-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("a scratch folder");

    for (name, contents, opens) in [
        ("report.pdf", &b"%PDF-1.7\n"[..], true),
        ("empty.txt", b"", true),
        ("short", b"#", true),
        ("photo", b"\x7fELF\x02\x01", false),
        ("notes", b"#!/bin/sh\n", false),
    ] {
        let path = folder.join(name);
        std::fs::write(&path, contents).expect("a file");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .expect("the execute bits");
        if opens {
            portal.answer(0, Results::new());
        }
        assert_eq!(
            settle(&mut host, launcher.open_path(&path)),
            Ok(if opens {
                Ok(())
            } else {
                Err(LaunchError::NotADocument)
            }),
            "{name}"
        );
    }
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn without_a_portal_on_the_bus_the_services_are_unavailable() {
    let bus = PrivateBus::start();
    let plugin = PortalOnBus::new(bus.address.as_str());
    let (mut host, launcher) = acquire::<LauncherCapability>(&plugin);
    let launcher = launcher.expect("the launcher is handed out before the bus is asked");
    let uri =
        ExternalUri::try_new("mailto:someone@example.com", &[Scheme::MAILTO]).expect("a mail URI");
    let answered: Result<LaunchResult, AbandonedReason> =
        settle(&mut host, launcher.open_uri(&uri));
    assert!(
        matches!(answered, Ok(Err(LaunchError::Unsupported(_)))),
        "{answered:?}"
    );

    // No bus at all: the address names no socket.
    let missing = std::env::temp_dir().join(format!("flui-no-bus-{}", std::process::id()));
    let plugin = PortalOnBus::new(format!("unix:path={}", missing.display()));
    let (mut host, dialogs) = acquire::<FileDialogCapability>(&plugin);
    let dialogs = dialogs.expect("the dialogs are handed out before the bus is asked");
    let answered = settle(&mut host, dialogs.open(OpenRequest::files()));
    assert!(
        matches!(answered, Ok(Err(DialogError::Unsupported(_)))),
        "{answered:?}"
    );
}

#[test]
fn an_installed_portal_that_is_not_running_is_started_first() {
    let services =
        std::env::temp_dir().join(format!("flui-system-services-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&services);
    std::fs::create_dir_all(&services).expect("a service directory");
    let started = services.join("started");
    // The bus runs this to start the portal; the test then serves the
    // stand-in under the portal's name, which completes the start.
    std::fs::write(
        services.join("org.freedesktop.portal.Desktop.service"),
        format!(
            "[D-BUS Service]\nName=org.freedesktop.portal.Desktop\n\
             Exec=/bin/sh -c \"touch '{}'; exec sleep 20\"\n",
            started.display()
        ),
    )
    .expect("the service file is written");
    let bus = PrivateBus::with_services(&services);
    let plugin = PortalOnBus::new(bus.address.as_str());
    let (mut host, launcher) = acquire::<LauncherCapability>(&plugin);
    let launcher = launcher.expect("the portal provides a launcher on Linux");

    let uri = ExternalUri::try_new("https://example.com/", &[Scheme::HTTPS]).expect("a web URI");
    let slot = outcome_slot::<Result<LaunchResult, AbandonedReason>>();
    let into = Rc::clone(&slot);
    launcher
        .open_uri(&uri)
        .on_complete(move |outcome| *into.borrow_mut() = Some(outcome));
    pump_until(&mut host, "the bus starts the portal", || started.exists());
    let portal = StandIn::serve_on(bus);
    pump_until(&mut host, "the started portal answers", || {
        slot.borrow().is_some()
    });
    assert_eq!(slot.borrow_mut().take(), Some(Ok(Ok(()))));
    assert_eq!(
        portal.calls(),
        [Call::OpenUri {
            parent: String::new(),
            uri: "https://example.com/".to_owned(),
        }]
    );
    let _ = std::fs::remove_dir_all(&services);
}

#[test]
fn a_session_bus_that_restarts_is_connected_to_again() {
    let directory =
        std::env::temp_dir().join(format!("flui-system-restart-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).expect("a bus directory");
    let socket = directory.join("bus");
    let listen = format!("unix:path={}", socket.display());
    // The address names the socket alone, as a session's does: the
    // restarted bus has another identity.
    let plugin = PortalOnBus::new(listen.as_str());
    let (mut host, launcher) = acquire::<LauncherCapability>(&plugin);
    let launcher = launcher.expect("the portal provides a launcher on Linux");
    let uri = ExternalUri::try_new("https://example.com/", &[Scheme::HTTPS]).expect("a web URI");

    let portal = StandIn::serve_on(PrivateBus::configured(&directory, &listen));
    assert_eq!(settle(&mut host, launcher.open_uri(&uri)), Ok(Ok(())));
    drop(portal);
    let _ = std::fs::remove_file(&socket);
    // The bus's end reaches the portal's connection.
    #[expect(
        clippy::disallowed_methods,
        reason = "ADR-0634: the portal's connection does not tell that it met the end of the bus"
    )]
    std::thread::sleep(Duration::from_millis(200));

    let portal = StandIn::serve_on(PrivateBus::configured(&directory, &listen));
    assert_eq!(
        settle(&mut host, launcher.open_uri(&uri)),
        Ok(Ok(())),
        "the request after the restart reaches the new bus"
    );
    assert_eq!(portal.calls().len(), 1);
    drop(portal);
    let _ = std::fs::remove_dir_all(&directory);
}
#[test]
fn a_named_pipe_without_a_writer_does_not_stall_the_caller() {
    let portal = StandIn::serve();
    let (mut host, launcher) = acquire::<LauncherCapability>(&portal.plugin());
    let launcher = launcher.expect("the portal provides a launcher on Linux");
    let fifo = std::env::temp_dir().join(format!("flui-system-fifo-{}", std::process::id()));
    let _ = std::fs::remove_file(&fifo);
    let status = Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .expect("mkfifo runs");
    assert!(status.success(), "a named pipe is made");
    // A blocked open would otherwise hang the test: a writer arrives late.
    let late = fifo.clone();
    let writer = std::thread::spawn(move || {
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0634: the writer comes late on purpose, after the caller had time to stall"
        )]
        std::thread::sleep(Duration::from_secs(3));
        let _ = std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&late);
    });

    let asked = Instant::now();
    let completion = launcher.open_path(&fifo);
    assert!(
        asked.elapsed() < Duration::from_secs(1),
        "asking returned after {:?}",
        asked.elapsed()
    );
    assert_eq!(
        settle(&mut host, completion),
        Ok(Err(LaunchError::NotADocument))
    );
    assert!(
        asked.elapsed() < Duration::from_secs(1),
        "settling a named pipe without a writer stalled for {:?}",
        asked.elapsed()
    );
    writer.join().expect("the writer ends");
    let _ = std::fs::remove_file(&fifo);
}

#[test]
fn an_unlinked_document_is_refused_as_not_a_document() {
    let portal = StandIn::serve();
    let (mut host, launcher) = acquire::<LauncherCapability>(&portal.plugin());
    let launcher = launcher.expect("the portal provides a launcher on Linux");
    let temp =
        std::env::temp_dir().join(format!("flui-system-unlinked-{}.txt", std::process::id()));
    std::fs::write(&temp, b"gone").expect("a temporary document");
    let held = std::fs::File::open(&temp).expect("opened before unlink");
    std::fs::remove_file(&temp).expect("unlinked while descriptor stays open");
    let proc_fd = std::path::PathBuf::from(format!(
        "/proc/self/fd/{}",
        std::os::fd::AsRawFd::as_raw_fd(&held)
    ));
    assert_eq!(
        settle(&mut host, launcher.open_path(&proc_fd)),
        Ok(Err(LaunchError::NotADocument))
    );
    drop(held);
}

/// Pump `host` until `ready` holds.
pub(crate) fn pump_until(host: &mut HeadlessHost, what: &str, mut ready: impl FnMut() -> bool) {
    eventually(what, Duration::from_secs(10), || {
        if ready() {
            return Some(());
        }
        turn(host);
        None
    });
}

#[test]
fn a_response_from_another_client_is_not_heard() {
    let portal = StandIn::serve();
    let (mut host, dialogs) = acquire::<FileDialogCapability>(&portal.plugin());
    let dialogs = dialogs.expect("the portal provides dialogs on Linux");
    portal.hold();

    let slot = outcome_slot::<Result<OpenResult, AbandonedReason>>();
    let into = Rc::clone(&slot);
    dialogs
        .open(OpenRequest::files())
        .on_complete(move |outcome| *into.borrow_mut() = Some(outcome));
    pump_until(&mut host, "the dialog reached the portal", || {
        !portal.held().is_empty()
    });
    let (caller, path) = portal.held().remove(0);

    // Another client answers first, sent to the caller directly.
    let rogue =
        zruntime::block_on(zbus::connection::Builder::address(portal.bus.address.as_str()).build())
            .expect("another client connects");
    zruntime::block_on(rogue.emit_signal(
        Some(caller.as_str()),
        path.as_str(),
        "org.freedesktop.portal.Request",
        "Response",
        &(0_u32, uris(&["file:///etc/shadow"])),
    ))
    .expect("the forged response is sent");
    for _ in 0..20 {
        turn(&mut host);
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0634: a forged answer that is not taken tells nobody"
        )]
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(slot.borrow().is_none(), "the forged answer was not taken");

    portal.release(&path, 1, Results::new());
    pump_until(&mut host, "the portal's own answer", || {
        slot.borrow().is_some()
    });
    assert_eq!(slot.borrow_mut().take(), Some(Ok(Ok(None))));
}

#[test]
fn a_portal_that_leaves_before_answering_ends_the_dialog_and_frees_the_window() {
    let mut portal = StandIn::serve();
    let (mut host, dialogs) = acquire::<FileDialogCapability>(&portal.plugin());
    let dialogs = dialogs.expect("the portal provides dialogs on Linux");
    portal.hold();

    let slot = outcome_slot::<Result<OpenResult, AbandonedReason>>();
    let into = Rc::clone(&slot);
    dialogs
        .open(OpenRequest::files())
        .on_complete(move |outcome| *into.borrow_mut() = Some(outcome));
    pump_until(&mut host, "the dialog reached the portal", || {
        !portal.held().is_empty()
    });
    portal.depart();
    pump_until(&mut host, "the dialog ended", || slot.borrow().is_some());
    let ended = slot.borrow_mut().take();
    assert!(
        matches!(ended, Some(Ok(Err(DialogError::Unsupported(_))))),
        "{ended:?}"
    );

    // The window is free again: the next dialog is not `Busy`.
    let next = settle(&mut host, dialogs.save(SaveRequest::new()));
    assert!(
        matches!(next, Ok(Err(DialogError::Unsupported(_)))),
        "{next:?}"
    );
}

#[test]
fn a_dropped_dialog_closes_its_portal_request_and_frees_the_window() {
    let portal = StandIn::serve();
    let (mut host, dialogs) = acquire::<FileDialogCapability>(&portal.plugin());
    let dialogs = dialogs.expect("the portal provides dialogs on Linux");
    portal.hold();

    let dialog = dialogs.open(OpenRequest::files());
    pump_until(&mut host, "the dialog reached the portal", || {
        !portal.held().is_empty()
    });
    let (_, path) = portal.held().remove(0);
    drop(dialog);
    pump_until(&mut host, "the portal's request was closed", || {
        !portal.closed().is_empty()
    });
    assert_eq!(portal.closed(), [path], "the dropped dialog's own request");

    // Not `Busy`: the next dialog reaches the portal.
    let next = dialogs.save(SaveRequest::new());
    pump_until(&mut host, "the next dialog reached the portal", || {
        portal.held().len() == 2
    });
    let (_, next_path) = portal.held().remove(1);
    portal.release(&next_path, 1, Results::new());
    assert_eq!(settle(&mut host, next), Ok(Ok(None)));
}

/// The portal's launches are work off the owner thread, bounded per UI
/// runtime: while every place is held by a launch the portal has not
/// answered, the next one is refused at once, `Unavailable`, without a call
/// to the portal; each answered launch gives its place back.
#[test]
fn a_launch_past_the_runtimes_bound_on_requests_is_refused_at_once() {
    /// More launches than any bound a runtime keeps.
    const ATTEMPTS: usize = 64;
    let portal = StandIn::serve();
    portal.hold();
    let (mut host, launcher) = acquire::<LauncherCapability>(&portal.plugin());
    let launcher = launcher.expect("the portal provides a launcher on Linux");
    let uri = ExternalUri::try_new("https://example.com/", &[Scheme::HTTPS]).expect("a web URI");

    let mut held = Vec::new();
    let mut refused = None;
    for _ in 0..ATTEMPTS {
        let slot = outcome_slot::<Result<LaunchResult, AbandonedReason>>();
        let into = Rc::clone(&slot);
        launcher
            .open_uri(&uri)
            .on_complete(move |outcome| *into.borrow_mut() = Some(outcome));
        // A refusal settles at the next owner turn; a held launch answers
        // nothing until the portal does.
        for _ in 0..4 {
            turn(&mut host);
        }
        if slot.borrow().is_some() {
            refused = slot.borrow_mut().take();
            break;
        }
        held.push(slot);
    }
    let Some(refused) = refused else {
        panic!("{ATTEMPTS} launches went to the portal: none was refused");
    };
    assert!(
        !held.is_empty(),
        "a launch holds a place before any is refused"
    );
    match refused {
        Ok(Err(LaunchError::Unsupported(unsupported))) => assert_eq!(
            unsupported.reason,
            flui_platform::UnsupportedReason::Unavailable
        ),
        other => panic!("the launch past the bound is refused: {other:?}"),
    }
    pump_until(&mut host, "every held launch reached the portal", || {
        portal.held().len() == held.len()
    });
    assert_eq!(
        portal.calls().len(),
        held.len(),
        "the refused launch never reached the portal"
    );

    for (_, path) in portal.held() {
        portal.release(&path, 0, Results::new());
    }
    for slot in &held {
        pump_until(&mut host, "a released launch answered", || {
            slot.borrow().is_some()
        });
        assert_eq!(*slot.borrow(), Some(Ok(Ok(()))));
    }
    // Every place is free again: the next launch reaches the portal.
    let _next = launcher.open_uri(&uri);
    pump_until(&mut host, "the next launch reached the portal", || {
        portal.calls().len() == held.len() + 1
    });
}
