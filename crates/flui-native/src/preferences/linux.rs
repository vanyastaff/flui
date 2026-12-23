//! The Linux host's system preferences: the Settings portal
//! (`org.freedesktop.portal.Settings`) on the session bus, observed for one
//! incarnation of the owner's loop. Both Linux hosts read it: the Wayland and
//! X11 hosts.
//!
//! D-Bus runs on the existing background executor. The owner only reads an
//! immutable accepted snapshot; no portal request runs in build/layout/paint.
//! The watch is told of changes and reads when told: a signal, a change of the
//! portal's owner or a retry is one `ReadAll` call, whose answer
//! ([`settings`]) is published as one snapshot.
//!
//! The portal reports motion, contrast, text scale, the color scheme, the
//! accent colour and GNOME's clock format and overlay scrolling; the preferred
//! languages and the regional formats set apart from them (`LC_TIME`,
//! `LC_MEASUREMENT`) come from the process environment, read once, as gettext
//! and glibc read them.

use std::{
    sync::{Arc, Weak, mpsc},
    time::Duration,
};

use flui_foundation::sync::CrossThreadMutex;
use flui_platform::{Brightness, SystemPreferences};
use futures_util::{FutureExt, StreamExt};
use zbus::Proxy;

use crate::{
    PlatformError, executor::NativeExecutor, owner::signal::OwnerSignal,
    owner::sources::SystemPreferenceSource, preferences::locales as preferred_locales,
    preferences::regional, preferences::retries::Retries,
};

mod settings;

use settings::{Missing, NAMESPACES, PortalSettings, Setting, SettingsReply};

/// How long a read may take. Nothing waits for it but the watch, and the bus
/// holds the first call while it starts the portal, which takes a fraction of
/// a second on a session that has just begun.
const READ_TIMEOUT: Duration = Duration::from_secs(5);

/// How long the host's start waits for the first answer, and a connection to
/// the bus may take.
const BOOTSTRAP_TIMEOUT: Duration = Duration::from_millis(500);

/// The retries of a read that failed in a way that passes by itself
/// (`heals_by_itself`), or that the portal answered with no observed setting:
/// 1, 2, 4, 8 and 16 s after each, then none until the portal next signals a
/// change or changes hands.
const READ_RETRIES: Retries = Retries::new(Duration::from_secs(1), 5);

/// The retries of a session bus that does not answer, or of a connection that
/// ended before the portal answered on it: 1 to 32 s apart, the last a minute
/// after the first attempt, then the watch ends. A connection on which the
/// portal answered starts the schedule over when it ends.
const CONNECT_RETRIES: Retries = Retries::new(Duration::from_secs(1), 6);

/// When the watch connects again: on its schedule after a connection that
/// failed or ended with the portal never answering on it, and on a fresh
/// schedule after one on which the portal answered. A bus that accepts a
/// client and drops it costs the schedule's attempts, not a reconnection a
/// second for good.
#[derive(Debug, Clone, Copy)]
struct ConnectRetry {
    schedule: Retries,
    spent: u32,
}

impl ConnectRetry {
    const fn new(schedule: Retries) -> Self {
        Self { schedule, spent: 0 }
    }

    /// The pause before the next connection, after one on which the portal
    /// answered a read (`answered`) or not; `None` once the schedule is spent.
    fn pause_after(&mut self, answered: bool) -> Option<Duration> {
        if answered {
            self.spent = 0;
        }
        let pause = self.schedule.pause(self.spent)?;
        self.spent += 1;
        Some(pause)
    }
}

struct Observation {
    active: bool,
    accepted: SystemPreferences,
    /// The portal's `color-scheme`, kept beside the host-wide snapshot because
    /// brightness is presentation-specific (ADR-0172): each window reports it
    /// through the window state's `brightness`.
    appearance: Brightness,
}

/// The portal's observation and the task that keeps it, which a Linux host's loop
/// starts as it runs.
pub(crate) struct PreferenceSource {
    observation: Arc<CrossThreadMutex<Observation>>,
    task: tokio::task::JoinHandle<()>,
}

impl std::fmt::Debug for PreferenceSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreferenceSource").finish_non_exhaustive()
    }
}

impl SystemPreferenceSource for PreferenceSource {
    fn sample(&self) -> Result<SystemPreferences, PlatformError> {
        Ok(self.observation.lock().accepted.clone())
    }

    /// The portal's worker accepts what it reads and wakes the owner for it.
    fn delivered(&self, _: &SystemPreferences) {}
}

/// The native Linux loops start the portal's watch as they run, and their
/// windows follow the portal's colour scheme.
impl crate::owner::linux::LinuxPreferences for PreferenceSource {
    /// The accepted `color-scheme`; light until the portal says otherwise.
    fn appearance(&self) -> Brightness {
        self.observation.lock().appearance
    }
}

impl PreferenceSource {
    /// Start watching the portal on `executor`, waking the owner behind
    /// `signal` when what it accepted changes. Waits a bounded moment for the
    /// first answer, so the first sample usually has one.
    pub(crate) fn new(executor: &NativeExecutor, signal: &Arc<OwnerSignal>) -> Arc<Self> {
        // The environment does not change under a running process.
        let var = |name: &str| std::env::var(name).ok();
        let locales = preferred_locales::from_posix_environment(var);
        let regional =
            regional::from_posix_environment(var, locales.as_deref().and_then(<[_]>::first));
        let accepted = match locales {
            Some(locales) => SystemPreferences::default().with_locales(locales),
            None => SystemPreferences::default(),
        }
        .with_regional(regional);
        let observation = Arc::new(CrossThreadMutex::new(Observation {
            active: true,
            accepted,
            appearance: Brightness::Light,
        }));
        let (ready, receiver) = mpsc::sync_channel(1);
        let task = executor.handle().spawn(observe(
            Arc::clone(&observation),
            Arc::downgrade(signal),
            Some(ready),
        ));
        // Bootstrap is an IO edge before on_ready, not a frame callback. A
        // missing or stalled bus cannot prevent the host from starting. Its
        // observation remains unknown until a later successful owner update.
        let _ = receiver.recv_timeout(BOOTSTRAP_TIMEOUT);
        Arc::new(Self { observation, task })
    }
}

impl Drop for PreferenceSource {
    fn drop(&mut self) {
        self.observation.lock().active = false;
        self.task.abort();
    }
}

/// The portal's settings between one read and the next, across connections,
/// and where what they make of the preferences goes.
struct Watch<'a> {
    observation: &'a CrossThreadMutex<Observation>,
    signal: &'a Weak<OwnerSignal>,
    /// What the process environment gives, which every snapshot is made over.
    environment: SystemPreferences,
    settings: PortalSettings,
}

impl<'a> Watch<'a> {
    /// A watch that has read nothing: the observation is what the environment
    /// gave.
    fn new(observation: &'a CrossThreadMutex<Observation>, signal: &'a Weak<OwnerSignal>) -> Self {
        Self {
            observation,
            signal,
            environment: observation.lock().accepted.clone(),
            settings: PortalSettings::default(),
        }
    }

    /// Read every observed setting in one call, and publish what they make as
    /// one snapshot: the owner never sees one setting of a change without the
    /// others the portal had by then.
    async fn read(&mut self, proxy: &Proxy<'_>, missing: Missing) -> ReadOutcome {
        match proxy
            .call::<_, _, SettingsReply>("ReadAll", &(NAMESPACES.as_slice(),))
            .await
        {
            Ok(reply) => {
                if self.settings.take(reply, missing) {
                    self.publish();
                    ReadOutcome::Answered
                } else {
                    ReadOutcome::Retry
                }
            }
            Err(error) if heals_by_itself(&error) => ReadOutcome::Retry,
            Err(_) => ReadOutcome::Waits,
        }
    }

    /// Accept what the settings make, then wake the owner if it changed
    /// anything.
    fn publish(&self) {
        let accepted = self.settings.preferences(&self.environment);
        let appearance = self.settings.appearance();
        let changed = {
            let mut observation = self.observation.lock();
            let changed = observation.active
                && (observation.accepted != accepted || observation.appearance != appearance);
            if changed {
                observation.accepted = accepted;
                observation.appearance = appearance;
            }
            changed
        };
        if changed && let Some(signal) = self.signal.upgrade() {
            // OwnerSignal retains delivery debt across missing/replaced hooks and
            // failed transport. It never invokes the UI callback on this worker.
            let _ = signal.wake();
        }
    }
}

/// Keep the observation for as long as a session bus answers: connect, and
/// connect again on [`CONNECT_RETRIES`]' schedule when the bus does not
/// answer or a connection ends. With no bus for that long the watch ends:
/// the observation stays what the environment and any earlier read gave.
async fn observe(
    observation: Arc<CrossThreadMutex<Observation>>,
    signal: Weak<OwnerSignal>,
    ready: Option<mpsc::SyncSender<()>>,
) {
    observe_through(
        &observation,
        &signal,
        ready,
        session_connection,
        CONNECT_RETRIES,
    )
    .await;
}

/// [`observe`] over the connections `connect` makes, retried on `schedule`.
async fn observe_through<F>(
    observation: &CrossThreadMutex<Observation>,
    signal: &Weak<OwnerSignal>,
    mut ready: Option<mpsc::SyncSender<()>>,
    mut connect: impl FnMut() -> F,
    schedule: Retries,
) where
    F: Future<Output = zbus::Result<zbus::Connection>>,
{
    let mut watch = Watch::new(observation, signal);
    let mut retries = ConnectRetry::new(schedule);
    loop {
        let mut answered = false;
        if let Ok(connection) = connect().await {
            // A connection that cannot subscribe is a failed attempt like one
            // that does not connect.
            let _: zbus::Result<()> =
                observe_connection(&connection, &mut watch, &mut ready, &mut answered).await;
        }
        if let Some(ready) = ready.take() {
            let _ = ready.send(());
        }
        let Some(pause) = retries.pause_after(answered) else {
            return;
        };
        tokio::time::sleep(pause).await;
    }
}

/// A connection to the session bus, or why there is none within
/// [`BOOTSTRAP_TIMEOUT`].
async fn session_connection() -> zbus::Result<zbus::Connection> {
    tokio::time::timeout(BOOTSTRAP_TIMEOUT, async {
        zbus::connection::Builder::session()
            .method_timeout(READ_TIMEOUT)
            .build()
            .await
    })
    .await
    .map_err(|_| zbus::Error::Failure("session bus connection timed out".into()))?
}

/// Watch the portal over `connection` until it ends (`Ok`), or fail to
/// subscribe to it (`Err`); `answered` is set once the portal answered a read.
///
/// A signal says that a setting changed, never what the setting is: the portal
/// passes on the signals of every backend, and the one that sent it may not be
/// the one whose value the portal answers. So a signal is a reason to read, and
/// the read answers every signal queued before it: a change of theme that
/// changes ten settings costs a read as it starts and one as it ends.
async fn observe_connection(
    connection: &zbus::Connection,
    watch: &mut Watch<'_>,
    ready: &mut Option<mpsc::SyncSender<()>>,
    answered: &mut bool,
) -> zbus::Result<()> {
    let proxy = Proxy::new(
        connection,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Settings",
    )
    .await?;
    // Both subscriptions precede the read: a setting change or a replacement
    // service during bootstrap remains queued for another observation.
    let mut changes = proxy.receive_signal("SettingChanged").await?;
    let mut owners = proxy.receive_owner_changed().await?;
    let mut missing = Missing::Withdraws;
    let mut retry = ReadRetry::new();
    loop {
        while changes.next().now_or_never().flatten().is_some() {}
        let outcome = watch.read(&proxy, missing).await;
        if outcome == ReadOutcome::Answered {
            *answered = true;
            missing = Missing::Keeps;
        }
        retry.settle(outcome);
        if let Some(ready) = ready.take() {
            let _ = ready.send(());
        }
        // A portal without the Settings interface or with no owner at all is
        // not read again until it signals or changes hands.
        loop {
            tokio::select! {
                message = changes.next() => match message {
                    None => return Ok(()),
                    Some(message) if is_observed(&message) => {
                        retry = ReadRetry::new();
                        break;
                    }
                    Some(_) => {}
                },
                owner = owners.next() => {
                    if owner.is_none() {
                        return Ok(());
                    }
                    missing = Missing::Withdraws;
                    retry = ReadRetry::new();
                    break;
                }
                () = sleep_until(retry.due) => break,
            }
        }
    }
}

/// Whether a `SettingChanged` signal names a setting the snapshot observes.
fn is_observed(message: &zbus::Message) -> bool {
    message
        .body()
        .deserialize::<(&str, &str, zbus::Variant<'_>)>()
        .is_ok_and(|(namespace, key, _)| Setting::of(namespace, key).is_some())
}

/// Sleep until `due`; never, for `None`: no read is due.
async fn sleep_until(due: Option<tokio::time::Instant>) {
    match due {
        Some(due) => tokio::time::sleep_until(due).await,
        None => std::future::pending().await,
    }
}

/// When the watch reads the portal again after a read: only after one that is
/// to be retried ([`ReadOutcome::Retry`]), on [`READ_RETRIES`]' schedule,
/// which a signal or a change of owner starts over.
#[derive(Debug)]
struct ReadRetry {
    spent: u32,
    due: Option<tokio::time::Instant>,
}

impl ReadRetry {
    const fn new() -> Self {
        Self {
            spent: 0,
            due: None,
        }
    }

    /// Schedule the next read from what the last one came to.
    fn settle(&mut self, outcome: ReadOutcome) {
        self.due = match outcome {
            ReadOutcome::Answered | ReadOutcome::Waits => None,
            ReadOutcome::Retry => READ_RETRIES.pause(self.spent).map(|pause| {
                self.spent += 1;
                tokio::time::Instant::now() + pause
            }),
        };
    }
}

/// What a read of the portal came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReadOutcome {
    /// The portal answered at least one observed setting.
    Answered,
    /// The read failed in a way that passes by itself, or the portal answered
    /// no observed setting at all. The portal folds a backend that has not
    /// started or has gone into no settings, and its return changes no owner
    /// on the bus and sends no signal, so only a read again finds it.
    Retry,
    /// The read failed in a way only the portal's next signal or owner can
    /// change: a portal without the Settings interface, no portal on the bus.
    Waits,
}

/// Whether a failed read can succeed on its own if asked again: the portal or
/// its backend took too long or failed for a moment. A service that is not
/// on the bus is waited for through `NameOwnerChanged`, and an interface the
/// portal lacks stays lacking.
fn heals_by_itself(error: &zbus::Error) -> bool {
    match error {
        // `method_timeout` elapsed.
        zbus::Error::InputOutput(error) => error.kind() == std::io::ErrorKind::TimedOut,
        zbus::Error::FDO(error) => matches!(
            **error,
            zbus::fdo::Error::NoReply(_)
                | zbus::fdo::Error::Timeout(_)
                | zbus::fdo::Error::TimedOut(_)
        ),
        zbus::Error::MethodError(name, _, _) => {
            name.as_str() == "org.freedesktop.portal.Error.Failed"
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests;
