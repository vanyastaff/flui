//! The Linux providers: the XDG desktop portal over the session bus
//! (`org.freedesktop.portal.Desktop`), which a sandboxed and an unsandboxed
//! application reach alike, and the launcher entry's progress signal.
//!
//! Each UI runtime keeps one [`Portal`] ([`ProviderContext::runtime_local`]):
//! a thread of its own runs a `zruntime` executor, with one session-bus
//! connection made on first use. A request is a task on that executor; it
//! answers its [`Resolver`](flui_platform::capability::Resolver) from there.
//! When the runtime ends, the portal cancels the tasks still waiting, which
//! drops their resolvers, so each waiting completion ends as
//! `ProviderDropped`, and the thread stops.
//!
//! A request that shows something names the acquiring widget's window as its
//! `parent_window` ([`with_parent`]): the window's
//! [`PortalParent`], held by the
//! request until it ends, so a Wayland window's export lasts exactly as long.
//!
//! An unsandboxed application is named to the portal by its id
//! ([`Bus::desktop`]), so the portal attributes its requests, its autostart
//! entry and its shortcuts to it; inside Flatpak or Snap the sandbox names it.
//!
//! [`ProviderContext::runtime_local`]: flui_platform::capability::ProviderContext::runtime_local

mod background;
mod dialogs;
mod grants;
mod launcher;
mod launcher_entry;
mod notifications;
mod os;
mod request;
mod secrets;
mod shortcuts;
mod status_item;
mod user_dirs;

/// A D-Bus `a{sv}` dictionary as zbus reads and writes it. Its keys are option
/// and result names a portal's specification defines, or names a portal sends,
/// never an id the process mints, so it keeps std's hasher.
#[expect(
    clippy::disallowed_types,
    reason = "a D-Bus a{sv} is keyed by names a portal specification defines or a portal sends"
)]
type Vardict<K, V> = std::collections::HashMap<K, V>;

use flui_foundation::IdMint;
use flui_foundation::sync::{CrossThreadMutex, CrossThreadMutexGuard};
use std::cell::RefCell;
use std::future::Future;
use std::num::NonZeroU64;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use flui_platform::PortalParent;
use flui_platform::capability::{CompletionSource, ProviderContext, WindowRef};
use flui_platform::launch::Launcher;
use flui_platform::{SystemFailure, Unsupported, UnsupportedReason};

use crate::autostart::Autostart;
use crate::dialog::FileDialogs;
use crate::grant::Grants;
use crate::notifications::Notifications;
use crate::notifications::lane::LaneNotifications;
use crate::off_owner::{OffOwner, Place};
use crate::os::Os;
use crate::providers::{NO_APP_ID, Providers, Provision};
use crate::secrets::Secrets;
use crate::secrets::lane::LaneSecrets;
use crate::shortcuts::GlobalShortcuts;
use crate::status_icon::StatusIcons;
use crate::taskbar::TaskbarEntry;
use crate::user_dirs::UserDirs;

pub(crate) use background::PortalAutostart;
pub(crate) use dialogs::PortalDialogs;
pub(crate) use launcher::PortalLauncher;
pub(crate) use launcher_entry::{EntryFeedSlot, LauncherEntry};
pub(crate) use shortcuts::PortalShortcuts;
pub(crate) use user_dirs::XdgUserDirs;

/// Why a portal request gave no answer of its own.
#[derive(Debug)]
pub(crate) enum PortalError {
    /// No session bus, no portal on it, or a portal that lacks the interface
    /// or the version the request needs.
    Unsupported(Unsupported),
    /// The portal or the bus failed, as the [`SystemFailure`] says.
    Failed(SystemFailure),
}

impl PortalError {
    /// The portal on this desktop lacks what the request needs: an interface
    /// its backend does not implement, or an older version of it. Trying
    /// again does not help.
    fn too_old() -> Self {
        Self::Unsupported(Unsupported::new(UnsupportedReason::NotOnThisDevice))
    }
}

impl From<zbus::Error> for PortalError {
    fn from(error: zbus::Error) -> Self {
        match error {
            zbus::Error::Address(_)
            | zbus::Error::Connection(..)
            | zbus::Error::InputOutput(_)
            | zbus::Error::Handshake(_) => {
                Self::Unsupported(Unsupported::new(UnsupportedReason::Unavailable))
            }
            zbus::Error::FDO(error)
                if matches!(
                    *error,
                    zbus::fdo::Error::ServiceUnknown(_) | zbus::fdo::Error::NameHasNoOwner(_)
                ) =>
            {
                Self::Unsupported(Unsupported::new(UnsupportedReason::Unavailable))
            }
            zbus::Error::FDO(error)
                if matches!(
                    *error,
                    zbus::fdo::Error::UnknownInterface(_)
                        | zbus::fdo::Error::UnknownMethod(_)
                        | zbus::fdo::Error::UnknownObject(_)
                        | zbus::fdo::Error::UnknownProperty(_)
                ) =>
            {
                Self::too_old()
            }
            zbus::Error::IncorrectType
            | zbus::Error::SignatureMismatch(..)
            | zbus::Error::ExcessData
            | zbus::Error::MissingField
            | zbus::Error::InvalidReply => Self::Failed(SystemFailure::MalformedAnswer),
            _ => Self::Failed(SystemFailure::Bus),
        }
    }
}

impl From<zbus::fdo::Error> for PortalError {
    fn from(error: zbus::fdo::Error) -> Self {
        Self::from(zbus::Error::from(error))
    }
}

/// What one request's owner side and its task share: whether the caller let
/// the request go.
struct DismissalState {
    dismissed: AtomicBool,
    event: zruntime::Event,
}

/// The owner side of a request: dropping it tells the request's task that
/// nobody waits for the answer any more, so the task closes the portal's
/// `Request` (the dialog goes down) instead of waiting for the user.
pub(crate) struct DismissOnDrop(Arc<DismissalState>);

impl Drop for DismissOnDrop {
    fn drop(&mut self) {
        self.0.dismissed.store(true, Ordering::Release);
        self.0.event.notify(usize::MAX);
    }
}

/// The task side of a request: when its caller let it go. The portal's own
/// retirement is one too, which every task of the portal shares
/// ([`Desktop::retired`]).
#[derive(Clone)]
pub(crate) struct Dismissal(Arc<DismissalState>);

impl Dismissal {
    /// A request's two sides.
    pub(crate) fn pair() -> (DismissOnDrop, Self) {
        let state = Arc::new(DismissalState {
            dismissed: AtomicBool::new(false),
            event: zruntime::Event::new(),
        });
        (DismissOnDrop(Arc::clone(&state)), Self(state))
    }

    /// Whether the caller has let the request go.
    pub(crate) fn is_dismissed(&self) -> bool {
        self.0.dismissed.load(Ordering::Acquire)
    }

    /// Completes once the caller has let the request go.
    pub(crate) async fn dismissed(&self) {
        // Listen before the check, so a drop the check misses is heard.
        let listener = self.0.event.listen();
        if !self.is_dismissed() {
            listener.await;
        }
    }
}

/// The portal's interfaces, each at the version a request needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Interface {
    pub(crate) name: &'static str,
    /// The oldest version that has what the request uses.
    pub(crate) since: u32,
}

impl Interface {
    pub(crate) const fn new(name: &'static str, since: u32) -> Self {
        Self { name, since }
    }
}

/// The portal on the bus, as one request reaches it: the connection, and the
/// unique name that owns `org.freedesktop.portal.Desktop` now, which every
/// call of the request goes to and every signal it hears must come from.
pub(crate) struct Desktop {
    pub(crate) connection: zbus::Connection,
    pub(crate) owner: zbus::names::OwnedUniqueName,
    /// Ends when the UI runtime that owns the portal retires: a request
    /// still showing something closes it then.
    pub(crate) retired: Dismissal,
    /// The versions the bus has read of this portal instance.
    versions: Arc<CrossThreadMutex<Versions>>,
    /// How long one call to the portal may take.
    call_timeout: std::time::Duration,
    /// The portal's executor, whose clock an answer is awaited on.
    timer: zruntime::SharedRuntime,
}

impl Desktop {
    /// Completes once a portal that was asked now and asks nobody itself
    /// should have answered.
    pub(crate) async fn silent(&self) {
        self.timer.sleep(self.call_timeout).await;
    }

    /// Check that the portal has `interface` at its version at least, before
    /// a request depends on it: an absent interface or an older version is
    /// [`UnsupportedReason::NotOnThisDevice`], never a call that hangs or
    /// fails in a way nobody can tell from a broken portal.
    ///
    /// Each interface is read once per portal instance.
    pub(crate) async fn require(&self, interface: Interface) -> Result<(), PortalError> {
        let known = {
            let versions = lock(&self.versions);
            (versions.portal.as_ref() == Some(&self.owner))
                .then(|| versions.reported.get(interface.name).copied())
                .flatten()
        };
        let version = if let Some(version) = known {
            version
        } else {
            let version = self.read_version(interface.name).await?;
            let mut versions = lock(&self.versions);
            if versions.portal.as_ref() != Some(&self.owner) {
                versions.portal = Some(self.owner.clone());
                versions.reported.clear();
            }
            versions.reported.insert(interface.name, version);
            version
        };
        if version >= interface.since {
            Ok(())
        } else {
            Err(PortalError::too_old())
        }
    }

    /// The version the portal reports of `interface`, `0` for one it does
    /// not serve.
    async fn read_version(&self, interface: &'static str) -> Result<u32, PortalError> {
        let properties = zbus::fdo::PropertiesProxy::builder(&self.connection)
            .destination(self.owner.as_str())
            .path(request::PATH)
            .build()
            .await?;
        let name = zbus::names::InterfaceName::try_from(interface)?;
        match properties.get(name, "version").await {
            Ok(version) => u32::try_from(version)
                .map_err(|_| PortalError::Failed(SystemFailure::MalformedAnswer)),
            // xdg-desktop-portal answers a property of an interface it does
            // not serve with `InvalidArgs`.
            Err(zbus::fdo::Error::InvalidArgs(_) | zbus::fdo::Error::UnknownProperty(_)) => Ok(0),
            Err(error) => Err(error.into()),
        }
    }
}

/// The application's id as the portal and the shell know it: the
/// composition root's checked `AppId` (ADR-0351), carried as its text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AppName(Arc<str>);

impl AppName {
    /// The name the composition root gave the application, if any.
    fn of(ctx: &ProviderContext<'_>) -> Option<Self> {
        ctx.app_id().map(|id| Self(id.as_str().into()))
    }

    /// A scenario's name for the application.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn scripted(id: &str) -> Self {
        Self(id.into())
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

/// Where the application stands with the portal's `Registry`.
#[derive(Default)]
struct Registration {
    /// The connection and the portal instance the application was named
    /// to, or found it could not be named to: a new connection or a portal
    /// that restarted needs naming again, and a task still on an old
    /// connection cannot mark a new one named.
    settled_with: Option<Peers>,
}

/// One connection to one portal instance, by their unique names.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Peers {
    connection: Option<zbus::names::OwnedUniqueName>,
    portal: zbus::names::OwnedUniqueName,
}

/// The interface versions one portal instance reported, read once per
/// instance: a portal that restarted may be another version.
#[derive(Default)]
struct Versions {
    portal: Option<zbus::names::OwnedUniqueName>,
    reported: rustc_hash::FxHashMap<&'static str, u32>,
}

/// How the providers reach the portal.
#[derive(Clone, Debug)]
pub(crate) struct Reach {
    /// The bus the portal is on; the session bus when `None`.
    pub(crate) address: Option<Arc<str>>,
    /// The application's id, which an unsandboxed application names itself
    /// to the portal by.
    pub(crate) app_id: Option<AppName>,
    /// How long one call to the bus may take before it fails, which bounds
    /// every call a request makes, the `Close` sent as the UI runtime retires
    /// included, and every answer that waits for no user.
    pub(crate) call_timeout: std::time::Duration,
}

/// The session bus, by the id the composition root names the application by,
/// with the reference D-Bus implementation's default time for a call.
impl Default for Reach {
    fn default() -> Self {
        Self {
            address: None,
            app_id: None,
            call_timeout: std::time::Duration::from_secs(25),
        }
    }
}

/// The bus connection the requests of one portal share, made by the first
/// request that needs it.
pub(crate) struct Bus {
    reach: Reach,
    connection: CrossThreadMutex<Option<zbus::Connection>>,
    registration: CrossThreadMutex<Registration>,
    /// What each portal instance reported of its interfaces.
    versions: Arc<CrossThreadMutex<Versions>>,
    /// Whether the process runs inside Flatpak or Snap, read once on the
    /// portal's thread.
    sandboxed: OnceLock<bool>,
    retired: Dismissal,
    /// The portal's executor, whose clock a renewal waits on.
    timer: zruntime::SharedRuntime,
}

impl Bus {
    fn new(reach: Reach, timer: zruntime::SharedRuntime, retired: Dismissal) -> Self {
        Self {
            reach,
            connection: CrossThreadMutex::new(None),
            registration: CrossThreadMutex::new(Registration::default()),
            versions: Arc::default(),
            sandboxed: OnceLock::new(),
            retired,
            timer,
        }
    }

    /// Completes once the UI runtime retired.
    pub(crate) async fn retired(&self) {
        self.retired.dismissed().await;
    }

    /// Completes after `wait`, on the portal's executor.
    pub(crate) async fn sleep(&self, wait: std::time::Duration) {
        self.timer.sleep(wait).await;
    }

    pub(crate) async fn connection(&self) -> Result<zbus::Connection, PortalError> {
        let existing = lock(&self.connection).clone();
        // A bus that went away closes the connection for good; the next
        // request connects again rather than reuse it.
        if let Some(connection) = existing.filter(|connection| !connection.is_closed()) {
            return Ok(connection);
        }
        let builder = match &self.reach.address {
            Some(address) => zbus::connection::Builder::address(&**address),
            None => zbus::connection::Builder::session(),
        };
        let builder = builder.method_timeout(self.reach.call_timeout);
        let connection = builder.build().await?;
        // Two requests may both connect; the open one stored first wins and
        // the other connection closes with its last clone.
        let mut stored = lock(&self.connection);
        let replaced = match &*stored {
            Some(winner) if !winner.is_closed() => return Ok(winner.clone()),
            _ => {
                // A new connection is a new peer: the portal knows it by no
                // id yet.
                lock(&self.registration).settled_with = None;
                stored.replace(connection.clone())
            }
        };
        drop(stored);
        // The closed connection it replaced is dropped after the lock.
        drop(replaced);
        Ok(connection)
    }

    /// A connection of the caller's own, for what the desktop drops as a
    /// connection ends.
    pub(crate) async fn connect_alone(&self) -> zbus::Result<zbus::Connection> {
        let builder = match &self.reach.address {
            Some(address) => zbus::connection::Builder::address(&**address),
            None => zbus::connection::Builder::session(),
        };
        let builder = builder.method_timeout(self.reach.call_timeout);
        builder.build().await
    }

    /// The portal as a request reaches it: connected, its current owner
    /// found (an installed portal that is not running is started first), and
    /// the application named to that owner when it runs unsandboxed with an
    /// id (`org.freedesktop.host.portal.Registry`), which the portal takes
    /// only before the connection's first portal call.
    pub(crate) async fn desktop(&self) -> Result<Desktop, PortalError> {
        let connection = self.connection().await?;
        let bus = zbus::fdo::DBusProxy::new(&connection).await?;
        let owner = request::owner(&bus, request::DESTINATION).await?;
        self.register(&connection, &owner).await;
        Ok(Desktop {
            connection,
            owner,
            retired: self.retired.clone(),
            versions: Arc::clone(&self.versions),
            call_timeout: self.reach.call_timeout,
            timer: self.timer.clone(),
        })
    }

    /// Name the application to `owner` once per portal instance. A portal
    /// older than the registry, one that refuses (the connection called it
    /// before, or it judges the process sandboxed), or a sandbox that names
    /// the application itself, leaves the requests attributed as the portal
    /// sees fit: no request fails for it.
    async fn register(&self, connection: &zbus::Connection, owner: &zbus::names::OwnedUniqueName) {
        let Some(app_id) = &self.reach.app_id else {
            return;
        };
        if *self.sandboxed.get_or_init(is_sandboxed) {
            return;
        }
        let peers = Peers {
            connection: connection.unique_name().cloned(),
            portal: owner.clone(),
        };
        if lock(&self.registration).settled_with.as_ref() == Some(&peers) {
            return;
        }
        let options = Vardict::<&str, zbus::Variant<'_>>::new();
        let _ = connection
            .call_method(
                Some(owner.as_str()),
                request::PATH,
                Some("org.freedesktop.host.portal.Registry"),
                "Register",
                &(app_id.as_str(), options),
            )
            .await;
        lock(&self.registration).settled_with = Some(peers);
    }
}

/// Whether the process runs in a sandbox that names it to the portal
/// itself: Flatpak (`/.flatpak-info`) or Snap (`SNAP` set by `snap run`).
fn is_sandboxed() -> bool {
    flui_platform::sandbox::is_flatpak() || std::env::var_os("SNAP").is_some()
}

/// `mutex`'s guard: a panic while one is held leaves only a value that is
/// whole (a connection, a registration), never one half written.
fn lock<T: Send>(mutex: &CrossThreadMutex<T>) -> CrossThreadMutexGuard<'_, T> {
    mutex.lock()
}

/// The executor thread of one portal and the requests still running on it.
struct Worker {
    runtime: zruntime::SharedRuntime,
    stop: Arc<zruntime::Event>,
    bus: Arc<Bus>,
    /// Dropped as the worker stops: every request still showing something
    /// closes it, and every watch ends.
    retire: Option<DismissOnDrop>,
    tasks: Vec<zruntime::Task<(), zruntime::Shared>>,
}

impl Worker {
    fn start(reach: Reach) -> std::io::Result<Self> {
        let runtime = zruntime::SharedRuntime::new()?;
        let stop = Arc::new(zruntime::Event::new());
        let stopped = stop.listen();
        let driven = runtime.clone();
        std::thread::Builder::new()
            .name("flui-portal".to_owned())
            .spawn(move || driven.block_on(stopped))?;
        let (retire, retired) = Dismissal::pair();
        let bus = Arc::new(Bus::new(reach, runtime.clone(), retired));
        Ok(Self {
            runtime,
            stop,
            bus,
            retire: Some(retire),
            tasks: Vec::new(),
        })
    }
}

/// How long the portal's thread outlives its UI runtime at most, while its
/// requests close what they show.
const DRAIN_BOUND: std::time::Duration = std::time::Duration::from_secs(30);

impl Drop for Worker {
    fn drop(&mut self) {
        // Each request hears the retirement, closes its `Request` or
        // `Session` (the dialog goes down, the shortcuts are unbound) and
        // ends, dropping its resolver and the window parent it holds; the
        // thread stops once all have, or at the bound, cancelling the rest.
        drop(self.retire.take());
        let tasks = std::mem::take(&mut self.tasks);
        let stop = Arc::clone(&self.stop);
        let timer = self.runtime.clone();
        self.runtime
            .spawn("portal drain", async move {
                let drained = std::pin::pin!(async {
                    for task in tasks {
                        // A request that panicked has ended all the same.
                        let _ = task.await;
                    }
                });
                let bound = std::pin::pin!(timer.sleep(DRAIN_BOUND));
                let _ = futures_util::future::select(drained, bound).await;
                stop.notify(usize::MAX);
            })
            .detach();
    }
}

/// One UI runtime's way to the desktop portal: started on first use and
/// ended with the runtime.
#[derive(Default)]
pub(crate) struct Portal {
    worker: RefCell<Option<Worker>>,
    tokens: IdMint<NonZeroU64>,
    reach: RefCell<Reach>,
    /// The runtime's off-owner places, on Linux the portal's.
    off_owner: OffOwner,
}

/// A request's place among the runtime's off-owner places, taken once the
/// portal's thread runs: what proves [`Portal::spawn_reserved`] may run it.
#[must_use = "the place is given back when it drops"]
pub(crate) struct Reservation(#[expect(dead_code, reason = "held for its drop")] Place);

impl Portal {
    /// Reach the portal as `reach` says, from the next start on.
    pub(crate) fn configure(&self, reach: Reach) {
        self.reach.replace(reach);
    }

    /// Start the portal's thread unless it runs; a request asks this first,
    /// so a refusal is answered rather than lost with the request.
    ///
    /// # Errors
    ///
    /// The thread or its executor could not be made.
    pub(crate) fn start(&self) -> Result<(), PortalError> {
        let mut worker = self.worker.borrow_mut();
        if worker.is_none() {
            let started = Worker::start(self.reach.borrow().clone());
            *worker = Some(started.map_err(|_| {
                PortalError::Unsupported(Unsupported::new(UnsupportedReason::Unavailable))
            })?);
        }
        Ok(())
    }

    /// Start the portal's thread unless it runs, and take one of the
    /// runtime's off-owner places for a request that reads the file system
    /// or waits on the portal: what [`Portal::spawn_reserved`] runs.
    ///
    /// # Errors
    ///
    /// The thread could not be made, or every place is taken
    /// (`Unavailable` either way).
    pub(crate) fn reserve(&self) -> Result<Reservation, PortalError> {
        self.start()?;
        self.off_owner
            .place()
            .map(Reservation)
            .ok_or(PortalError::Unsupported(Unsupported::new(
                UnsupportedReason::Unavailable,
            )))
    }

    /// The runtime's off-owner places, which the portal's requests take and
    /// every other piece of work off the owner thread (a save's write)
    /// takes its place in too.
    pub(crate) fn off_owner(&self) -> &OffOwner {
        &self.off_owner
    }

    /// Run `request` on the portal's thread, with the session bus, holding
    /// `reservation`'s place until it ends, cancelled at the drain included.
    pub(crate) fn spawn_reserved<F, Fut>(&self, reservation: Reservation, request: F)
    where
        F: FnOnce(Arc<Bus>) -> Fut,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.spawn(move |bus| {
            let request = request(bus);
            async move {
                let _place = reservation;
                request.await;
            }
        });
    }

    /// Run `request` on the portal's thread, with the session bus, holding
    /// no place: a request whose number something else bounds (a window's
    /// one dialog, a binding's watch, the launcher entry's latest state).
    ///
    /// # Panics
    ///
    /// When [`Portal::start`] has not succeeded first.
    pub(crate) fn spawn<F, Fut>(&self, request: F)
    where
        F: FnOnce(Arc<Bus>) -> Fut,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let mut worker = self.worker.borrow_mut();
        let worker = worker
            .as_mut()
            .expect("BUG: a request is spawned only after `Portal::start` succeeded");
        worker.tasks.retain(|task| !task.is_finished());
        let task = worker
            .runtime
            .spawn("portal request", request(Arc::clone(&worker.bus)));
        worker.tasks.push(task);
    }

    /// A handle token no other request of this portal used: the last part of
    /// the `Request` object's path, which the response is matched to.
    pub(crate) fn token(&self) -> String {
        named("flui", &self.tokens)
    }
}

/// The next handle token of `mint`, in the names `prefix` begins.
fn named(prefix: &str, mint: &IdMint<NonZeroU64>) -> String {
    let token = mint
        .next()
        .expect("BUG: portal handle token space exhausted");
    format!("{prefix}{token}")
}

/// Hand `then` the parent a portal request names, on the owner thread: no
/// window at once for a request with no window, else what the window answers
/// ([`WindowRef::portal_parent`]), a turn later. A window whose host let the
/// answer go names no window. When the owner retires first, `then` is
/// dropped unrun, and with it whatever it holds.
pub(crate) fn with_parent(
    window: Option<&WindowRef>,
    completions: &CompletionSource,
    then: impl FnOnce(PortalParent) + 'static,
) {
    let Some(window) = window else {
        then(PortalParent::none());
        return;
    };
    let (parent, answer) = completions.pending::<PortalParent>();
    window.portal_parent(answer);
    let mut then = Some(then);
    parent.on_complete(move |outcome| {
        if let Some(then) = then.take() {
            then(outcome.unwrap_or_default());
        }
    });
}

/// The Linux providers, the portal's, reached as `reach` says; one that names
/// no application id takes the one the composition root names it by.
pub(crate) fn providers(reach: Reach) -> Providers {
    let configure = move |ctx: &ProviderContext<'_>| {
        let portal = ctx.runtime_local::<Portal>();
        let mut reach = reach.clone();
        reach.app_id = reach.app_id.or_else(|| AppName::of(ctx));
        portal.configure(reach);
        portal
    };
    let launcher = configure.clone();
    let dialogs = configure.clone();
    let autostart = configure.clone();
    let shortcuts = configure.clone();
    let entry = configure.clone();
    let dirs = configure.clone();
    let secrets = configure.clone();
    let notifications = configure.clone();
    let status_icons = configure.clone();
    let grants = configure;
    Providers {
        launcher: Provision::provided(move |ctx: &ProviderContext<'_>| {
            Ok::<_, Unsupported>(Launcher::new(
                PortalLauncher::new(launcher(ctx), ctx.window(), ctx.completions().clone()),
                ctx,
            ))
        }),
        file_dialogs: Provision::provided(move |ctx: &ProviderContext<'_>| {
            FileDialogs::try_new(
                PortalDialogs::new(dialogs(ctx), ctx.completions().clone()),
                ctx,
            )
        }),
        autostart: Provision::provided(move |ctx: &ProviderContext<'_>| {
            Ok::<_, Unsupported>(Autostart::new(
                PortalAutostart::new(autostart(ctx), ctx),
                ctx,
            ))
        }),
        global_shortcuts: Provision::provided(move |ctx: &ProviderContext<'_>| {
            Ok::<_, Unsupported>(GlobalShortcuts::new(
                PortalShortcuts::new(shortcuts(ctx), ctx),
                ctx,
            ))
        }),
        taskbar: Provision::provided(move |ctx: &ProviderContext<'_>| {
            let portal = entry(ctx);
            let app_id = portal.reach.borrow().app_id.clone();
            let feed = std::sync::Arc::clone(&ctx.runtime_local::<EntryFeedSlot>().0);
            LauncherEntry::try_new(portal, app_id, feed).map(|entry| TaskbarEntry::new(entry, ctx))
        }),
        user_dirs: Provision::provided(move |ctx: &ProviderContext<'_>| {
            Ok::<_, Unsupported>(UserDirs::new(XdgUserDirs::new(dirs(ctx)), ctx))
        }),
        grants: Provision::provided(move |ctx: &ProviderContext<'_>| {
            Ok::<_, Unsupported>(Grants::new(grants::PortalGrants::new(grants(ctx)), ctx))
        }),
        spelling: Provision::provided(crate::spelling::linux::provide),
        // A desktop beeps through its window server (the X11 bell, Wayland's
        // `xdg_system_bell_v1`), whose connection is the core host's.
        sounds: Provision::Refused(UnsupportedReason::NotYetOnThisHost),
        status_icons: Provision::provided(move |ctx: &ProviderContext<'_>| {
            let portal = status_icons(ctx);
            let app = portal.reach.borrow().app_id.clone();
            Ok::<_, Unsupported>(StatusIcons::new(
                status_item::StatusNotifier::new(portal, app),
                ctx,
            ))
        }),
        secrets: Provision::provided(move |ctx: &ProviderContext<'_>| {
            let portal = secrets(ctx);
            let app = portal.reach.borrow().app_id.clone();
            let app = app.ok_or(Unsupported::new(NO_APP_ID))?;
            Ok::<_, Unsupported>(Secrets::new(
                LaneSecrets::new(ctx, move |service| {
                    // No place is free: the service drops unserved, which
                    // refuses what waits.
                    if let Ok(place) = portal.reserve() {
                        let app = app.clone();
                        portal.spawn_reserved(place, move |bus| {
                            crate::secrets::lane::serve(
                                service,
                                secrets::SecretService::new(bus, app),
                            )
                        });
                    }
                }),
                ctx,
            ))
        }),
        notifications: Provision::provided(move |ctx: &ProviderContext<'_>| {
            let portal = notifications(ctx);
            if portal.reach.borrow().app_id.is_none() {
                return Err(Unsupported::new(NO_APP_ID));
            }
            let backend = LaneNotifications::new(ctx, move |service| {
                // As above: with no place free, what waits is refused.
                if let Ok(place) = portal.reserve() {
                    portal.spawn_reserved(place, move |bus| {
                        crate::notifications::lane::serve(
                            service,
                            notifications::PortalNotifications::new(bus),
                        )
                    });
                }
            });
            Notifications::try_new(backend, ctx)
        }),
        // No portal shows a message box or a share sheet, and a desktop reads the
        // actions of an icon from the desktop entry: refused for good, never faked.
        message_boxes: Provision::Refused(UnsupportedReason::NotOnThisPlatform),
        share: Provision::Refused(UnsupportedReason::NotOnThisPlatform),
        quick_actions: Provision::Refused(UnsupportedReason::NotOnThisPlatform),
        os: Provision::provided(|ctx: &ProviderContext<'_>| {
            Ok::<_, Unsupported>(Os::new(os::LinuxOs::read(), ctx))
        }),
    }
}
