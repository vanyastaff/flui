//! Keeping the desktop session from going idle for a window that keeps its
//! screen on, over the session bus: a GNOME, KDE or Xfce desktop dims and locks
//! by its own idea of an idle user, which neither the X server's screen saver
//! nor, on many a desktop, a Wayland compositor speaks for.
//!
//! The desktop portal is asked first, which a sandboxed application reaches
//! too, and then the older `org.freedesktop.ScreenSaver`, for a desktop whose
//! portal has no backend for it. A desktop with neither idles as it likes. So
//! does one whose user forbade the portal's request to this application: the
//! portal says that it carries the request out and does nothing.

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::time::Duration;

use futures_util::StreamExt;
use tokio::sync::oneshot::{self, error::TryRecvError};
use zbus::{
    Connection, MatchRule, Message, MessageStream, OwnedObjectPath, OwnedVariant, Proxy, Variant,
    message, names::UniqueName,
};

use crate::executor::NativeExecutor;

/// How long to wait for the session bus.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
/// How long to wait for an answer: the bus may have to start the portal first.
const CALL_TIMEOUT: Duration = Duration::from_secs(25);

/// How long after the service that took the request is gone to ask again: a
/// desktop's services start anew within it, and one that fails at each request
/// is asked at this pace.
const ASK_AGAIN_AFTER: Duration = Duration::from_secs(3);

const PORTAL: &str = "org.freedesktop.portal.Desktop";
/// The portal's flag for "do not mark the session idle".
const IDLE: u32 = 8;
/// The portal's answer to a request it carries out
/// (`org.freedesktop.portal.Request::Response`); every other one is a refusal.
const GRANTED: u32 = 0;

/// What the desktop tells the user of the request.
const REASON: &str = "A window keeps the screen on";

/// A request that the desktop session does not go idle, which ends as this is
/// dropped. It holds a connection to the bus of its own, so the desktop drops
/// the request also where the process ends without a word.
#[derive(Debug)]
pub(crate) struct BusyDesktop {
    _until_dropped: oneshot::Sender<Infallible>,
}

impl BusyDesktop {
    /// Ask in the name of `application`. The answer comes later, and only the
    /// log hears that no service took the request.
    pub(crate) fn ask(executor: &NativeExecutor, application: &str) -> Self {
        let (until_dropped, dropped) = oneshot::channel();
        let application = application.to_owned();
        executor.handle().spawn(async move {
            if let Err(error) = keep(connect(), &application, dropped).await {
                tracing::info!(%error, "the desktop is not kept from going idle");
            }
        });
        Self {
            _until_dropped: until_dropped,
        }
    }
}

async fn connect() -> zbus::Result<Connection> {
    let connection = zbus::connection::Builder::session()
        .method_timeout(CALL_TIMEOUT)
        .build();
    tokio::time::timeout(CONNECT_TIMEOUT, connection)
        .await
        .map_err(|_| zbus::Error::Failure("session bus connection timed out".into()))?
}

/// Ask over the connection `connecting` makes, and take the request back once
/// `dropped` resolves. A request once sent is waited for, so that what a
/// service took is always taken back from it. Where the service that took it
/// goes away, the desktop is asked again.
///
/// # Errors
/// Neither service takes the request, or the bus is gone.
async fn keep(
    connecting: impl Future<Output = zbus::Result<Connection>>,
    application: &str,
    mut dropped: oneshot::Receiver<Infallible>,
) -> zbus::Result<()> {
    let connection = tokio::select! {
        _ = &mut dropped => return Ok(()),
        connection = connecting => connection?,
    };
    loop {
        let end_reason = match through_the_portal(&connection, &mut dropped).await {
            Ok(end_reason) => end_reason,
            Err(_) if matches!(dropped.try_recv(), Err(TryRecvError::Closed)) => return Ok(()),
            Err(refusal) => {
                tracing::debug!(%refusal, "the desktop portal keeps no session from idling");
                through_the_screen_saver(&connection, application, &mut dropped).await?
            }
        };
        match end_reason {
            EndReason::Dropped => return Ok(()),
            EndReason::ServiceGone => {
                tracing::debug!("the service that kept the desktop from idling is gone");
            }
        }
        tokio::select! {
            _ = &mut dropped => return Ok(()),
            () = tokio::time::sleep(ASK_AGAIN_AFTER) => {}
        }
    }
}

/// Why a request that a service took is over.
#[derive(Debug)]
enum EndReason {
    /// The hold was dropped, and the service told so.
    Dropped,
    /// The service left the bus, and its requests with it.
    ServiceGone,
}

/// Keep the session busy through the portal. It names the request at once and
/// may say later that the desktop behind it has no backend that works.
///
/// # Errors
/// The portal is not there, refuses, or answers what cannot be read.
async fn through_the_portal(
    connection: &Connection,
    dropped: &mut oneshot::Receiver<Infallible>,
) -> zbus::Result<EndReason> {
    // Listening before the request is made: its answer can come first.
    let mut answers = MessageStream::for_match_rule(
        MatchRule::builder()
            .msg_type(message::Type::Signal)
            .interface("org.freedesktop.portal.Request")
            .member("Response")
            .build()?,
        connection,
        None,
    )
    .await?;
    let portal = Proxy::new(
        connection,
        PORTAL,
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Inhibit",
    )
    .await?;
    let mut owners = portal.receive_owner_changed().await?;
    let options = BTreeMap::from([("reason", Variant::from(REASON))]);
    // No window is named: the portal shows no dialog for this request.
    let taken = portal.call_method("Inhibit", &("", IDLE, options)).await?;
    let request: OwnedObjectPath = taken.body().deserialize()?;
    let close = async || -> zbus::Result<()> {
        Proxy::new(
            connection,
            PORTAL,
            &request,
            "org.freedesktop.portal.Request",
        )
        .await?
        .call("Close", &())
        .await
    };
    loop {
        tokio::select! {
            _ = &mut *dropped => {
                close().await?;
                return Ok(EndReason::Dropped);
            }
            owner = owners.next() => if has_left(owner.ok_or_else(bus_gone)?, &taken) {
                return Ok(EndReason::ServiceGone);
            },
            answer = answers.next() => {
                let answer = answer.ok_or_else(bus_gone)??;
                if answer.header().path() != Some(&*request) {
                    continue;
                }
                match answer.body().deserialize::<(u32, BTreeMap<String, OwnedVariant>)>() {
                    Ok((GRANTED, _)) => {}
                    Ok((response, _)) => {
                        return Err(zbus::Error::Failure(format!(
                            "the portal answers {response}"
                        )));
                    }
                    Err(unread) => {
                        close().await?;
                        return Err(unread);
                    }
                }
            }
        }
    }
}

/// Keep the session busy through the screen saver's service.
///
/// # Errors
/// The service is not there or refuses.
async fn through_the_screen_saver(
    connection: &Connection,
    application: &str,
    dropped: &mut oneshot::Receiver<Infallible>,
) -> zbus::Result<EndReason> {
    let screen_saver = Proxy::new(
        connection,
        "org.freedesktop.ScreenSaver",
        "/org/freedesktop/ScreenSaver",
        "org.freedesktop.ScreenSaver",
    )
    .await?;
    let mut owners = screen_saver.receive_owner_changed().await?;
    let taken = screen_saver
        .call_method("Inhibit", &(application, REASON))
        .await?;
    let cookie: u32 = taken.body().deserialize()?;
    loop {
        tokio::select! {
            _ = &mut *dropped => {
                screen_saver.call::<_, _, ()>("UnInhibit", &cookie).await?;
                return Ok(EndReason::Dropped);
            }
            owner = owners.next() => if has_left(owner.ok_or_else(bus_gone)?, &taken) {
                return Ok(EndReason::ServiceGone);
            },
        }
    }
}

/// Whether the service that sent `taken` no longer owns its name, by the
/// `owner` it has now. A service the request itself started owns it since
/// before its answer.
fn has_left(owner: Option<UniqueName<'static>>, taken: &Message) -> bool {
    owner.as_ref() != taken.header().sender()
}

fn bus_gone() -> zbus::Error {
    zbus::Error::Failure("the session bus is gone".into())
}

#[cfg(test)]
mod tests;
