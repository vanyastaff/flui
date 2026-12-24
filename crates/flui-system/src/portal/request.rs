//! A portal call that answers through an `org.freedesktop.portal.Request`
//! object, and the `file://` URIs its answers carry.

use super::Vardict;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;

use flui_platform::{SystemFailure, Unsupported, UnsupportedReason};
use futures_util::StreamExt;
use futures_util::future::{Either, select};
use zbus::{MatchRule, MessageStream, OwnedObjectPath, OwnedVariant};

use super::{Desktop, Dismissal, Interface, PortalError};

pub(super) const DESTINATION: &str = "org.freedesktop.portal.Desktop";
pub(super) const PATH: &str = "/org/freedesktop/portal/desktop";
const REQUEST: &str = "org.freedesktop.portal.Request";
/// The bus driver's own name, the sender of its notices.
const BUS: &str = "org.freedesktop.DBus";

/// How a request ended.
pub(super) enum Response {
    /// Answered, with the portal's results.
    Answered(Vardict<String, OwnedVariant>),
    /// Cancelled by the user.
    Cancelled,
    /// Ended some other way, with the portal's response code (`2` for "the
    /// user interaction was ended in some other way").
    Ended(u32),
    /// The caller let the request go: its `Request` was closed, or it was
    /// never made. Nobody hears this answer.
    Dismissed,
}

/// Whom the portal asks before it answers a request, which says how long the
/// answer may take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Asks {
    /// The user, with something it may show: the answer comes when they give
    /// it, or never.
    User,
    /// Nobody: a portal that has not answered in the time one call to it may
    /// take ([`Desktop::silent`]) is not going to.
    Nobody,
}

/// A method of the portal that answers through a `Request`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Method {
    /// The interface it belongs to, at the version that has it.
    pub(super) interface: Interface,
    pub(super) name: &'static str,
    pub(super) asks: Asks,
}

impl Method {
    /// `name` of `interface`, which may put something to the user.
    pub(super) const fn asking_the_user(interface: Interface, name: &'static str) -> Self {
        Self {
            interface,
            name,
            asks: Asks::User,
        }
    }

    /// `name` of `interface`, which the portal answers by itself.
    pub(super) const fn asking_nobody(interface: Interface, name: &'static str) -> Self {
        Self {
            interface,
            name,
            asks: Asks::Nobody,
        }
    }
}

/// The path the portal gives an object of this connection's named `token`
/// under `kind` (`request` or `session`): the client knows it before the
/// call, so it can listen first.
pub(super) fn object_path(
    connection: &zbus::Connection,
    kind: &str,
    token: &str,
) -> Result<String, PortalError> {
    let sender = connection
        .unique_name()
        .ok_or(PortalError::Failed(SystemFailure::Bus))?
        .trim_start_matches(':')
        .replace('.', "_");
    Ok(format!("{PATH}/{kind}/{sender}/{token}"))
}

/// Call `method` on `desktop` and wait for its `Request`'s `Response`: as
/// long as it takes where the portal may ask the user, else as long as one
/// call to the portal may take, after which the request ends as unavailable.
///
/// `token` is the request's `handle_token`, already in `body`'s options: it
/// names the `Request` object before the call, so the subscription to its
/// response is in place before the portal can answer.
///
/// The call goes to the portal's current unique owner, and only a
/// `Response` sent by that owner is heard: another client on the bus can
/// send a signal to this connection directly, past any bus-side match rule,
/// but not under the portal's unique name. The portal leaving the bus before
/// it answers ends the request as unavailable.
///
/// A request with a `dismissal` ends when its caller lets it go: not made at
/// all when that happened first, otherwise closed through its `Request`
/// object's `Close`, which takes the portal's dialog down. A request whose
/// answer is overdue is closed the same way.
pub(super) async fn call<B>(
    desktop: &Desktop,
    method: Method,
    token: &str,
    body: &B,
    dismissal: Option<&Dismissal>,
) -> Result<Response, PortalError>
where
    B: serde::Serialize + zbus::DynamicType,
{
    let Desktop {
        connection,
        owner,
        retired,
        ..
    } = desktop;
    let expected = object_path(connection, "request", token)?;
    let mut departures = subscribe_departures(connection, DESTINATION).await?;
    let mut responses = subscribe(connection, owner.as_str(), &expected).await?;
    desktop.require(method.interface).await?;

    if retired.is_dismissed() || dismissal.is_some_and(Dismissal::is_dismissed) {
        return Ok(Response::Dismissed);
    }
    let reply = connection
        .call_method(
            Some(owner.as_str()),
            PATH,
            Some(method.interface.name),
            method.name,
            body,
        )
        .await?;
    let handle = reply.body().deserialize::<OwnedObjectPath>()?;
    if handle.as_str() != expected {
        // A portal older than `handle_token` names the object itself; its
        // answer can only be heard from here on.
        responses = subscribe(connection, owner.as_str(), handle.as_str()).await?;
    }

    // The portal left the bus, or is there and does not answer.
    let unavailable = std::pin::pin!(async {
        let departed = std::pin::pin!(departure(&mut departures, DESTINATION, owner.as_str()));
        let overdue = std::pin::pin!(async {
            match method.asks {
                Asks::User => std::future::pending::<()>().await,
                Asks::Nobody => desktop.silent().await,
            }
        });
        matches!(select(departed, overdue).await, Either::Right(_))
    });
    // The caller letting the request go, or the UI runtime retiring.
    let dismissed = std::pin::pin!(async {
        let caller = std::pin::pin!(async {
            match dismissal {
                Some(dismissal) => dismissal.dismissed().await,
                None => std::future::pending::<()>().await,
            }
        });
        let owner_retired = std::pin::pin!(retired.dismissed());
        let _ = select(caller, owner_retired).await;
    });
    let message = match select(responses.next(), select(unavailable, dismissed)).await {
        Either::Left((message, _)) => message.ok_or(PortalError::Failed(SystemFailure::Bus))??,
        Either::Right((Either::Left((overdue, _)), _)) => {
            if overdue {
                close(desktop, REQUEST, handle.as_str()).await;
            }
            return Err(PortalError::Unsupported(Unsupported::new(
                UnsupportedReason::Unavailable,
            )));
        }
        Either::Right((Either::Right(_), _)) => {
            close(desktop, REQUEST, handle.as_str()).await;
            return Ok(Response::Dismissed);
        }
    };
    let (code, results) = message
        .body()
        .deserialize::<(u32, Vardict<String, OwnedVariant>)>()?;
    Ok(match code {
        0 => Response::Answered(results),
        1 => Response::Cancelled,
        other => Response::Ended(other),
    })
}

/// Close the object of `interface` at `path`, a `Request` (the portal takes
/// its dialog down and sends no answer) or a `Session` (it unbinds the
/// shortcuts).
///
/// Waits for no reply: a portal that ended the object meanwhile answers an
/// error nobody needs, and one that answers nothing holds up nothing.
pub(super) async fn close(desktop: &Desktop, interface: &str, path: &str) {
    let close = zbus::Message::method_call(path, "Close")
        .destination(desktop.owner.as_str())
        .interface(interface)
        .with_flags(zbus::message::Flags::NO_REPLY_EXPECTED)
        .build(&());
    if let Ok(close) = close {
        let _ = desktop.connection.send(&close).await;
    }
}

/// The unique owner of `service`, starting an installed service that is not
/// running: asking for an owner does not start one.
pub(super) async fn owner(
    bus: &zbus::fdo::DBusProxy<'_>,
    service: &'static str,
) -> Result<zbus::names::OwnedUniqueName, PortalError> {
    let name = zbus::names::BusName::try_from(service)?;
    match bus.get_name_owner(name.clone()).await {
        Err(zbus::fdo::Error::NameHasNoOwner(_)) => {
            bus.start_service_by_name(zbus::names::WellKnownName::try_from(service)?, 0)
                .await
                .map_err(zbus::Error::from)?;
            Ok(bus.get_name_owner(name).await.map_err(zbus::Error::from)?)
        }
        owner => Ok(owner.map_err(zbus::Error::from)?),
    }
}

/// The `Response` signals `owner` sends on the `Request` object at `path`.
pub(super) async fn subscribe(
    connection: &zbus::Connection,
    owner: &str,
    path: &str,
) -> Result<MessageStream, PortalError> {
    let rule = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(owner)
        .interface(REQUEST)
        .member("Response")
        .path(path)
        .build()?;
    Ok(MessageStream::for_match_rule(rule, connection, None).await?)
}

/// The bus's notices that the name `service` changed owner: any change
/// means the owner a request was sent to is gone.
pub(super) async fn subscribe_departures(
    connection: &zbus::Connection,
    service: &'static str,
) -> Result<MessageStream, PortalError> {
    let rule = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(BUS)
        .interface("org.freedesktop.DBus")
        .member("NameOwnerChanged")
        .arg(0, service)
        .build()?;
    Ok(MessageStream::for_match_rule(rule, connection, None).await?)
}

/// Wait until the bus says `owner` no longer owns the name of its `service`,
/// or the connection ends.
pub(super) async fn departure(departures: &mut MessageStream, service: &str, owner: &str) {
    while let Some(message) = departures.next().await {
        if message.is_ok_and(|message| owner_left(&message, service, owner)) {
            return;
        }
    }
}

/// Whether `message` is the bus's notice that `owner` gave up the
/// name `service`.
///
/// Checked here rather than left to the bus's match rule: a client can send
/// a signal to this connection directly, and whether a broker holds such a
/// signal to the rule is the broker's choice. The bus's own sender is one no
/// client can claim, and a notice about an earlier owner says nothing about
/// the one asked.
fn owner_left(message: &zbus::Message, service: &str, owner: &str) -> bool {
    let header = message.header();
    if header.sender().map(zbus::names::UniqueName::as_str) != Some(BUS) {
        return false;
    }
    let body = message.body();
    body.deserialize::<(&str, &str, &str)>()
        .is_ok_and(|(name, old, _new)| name == service && old == owner)
}

/// The local path a `file://` URI names, or `None` for any other URI: one
/// with another scheme, a remote host, or an escape that is not two hex
/// digits.
pub(super) fn file_path(uri: &str) -> Option<PathBuf> {
    let rest = uri
        .strip_prefix("file://")
        .or_else(|| uri.strip_prefix("FILE://"))?;
    let path = rest
        .strip_prefix("localhost")
        .unwrap_or(rest)
        .split(['?', '#'])
        .next()?;
    if !path.starts_with('/') {
        return None;
    }
    let mut bytes = Vec::with_capacity(path.len());
    let mut rest = path.as_bytes();
    while let Some((&byte, tail)) = rest.split_first() {
        if byte == b'%' {
            let [high, low, tail @ ..] = tail else {
                return None;
            };
            let hex = |digit: u8| char::from(digit).to_digit(16);
            let value = hex(*high)? * 16 + hex(*low)?;
            bytes.push(u8::try_from(value).expect("BUG: two hex digits fit a byte"));
            rest = tail;
        } else {
            bytes.push(byte);
            rest = tail;
        }
    }
    Some(PathBuf::from(OsString::from_vec(bytes)))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::file_path;

    #[test]
    fn a_file_uri_names_its_decoded_local_path() {
        let cases: [(&str, Option<&[u8]>); 9] = [
            ("file:///home/a/b.txt", Some(b"/home/a/b.txt")),
            ("file://localhost/tmp/x", Some(b"/tmp/x")),
            ("file:///tmp/with%20space", Some(b"/tmp/with space")),
            ("file:///tmp/%C3%A9t%C3%A9", Some("/tmp/été".as_bytes())),
            ("file:///tmp/raw%ff", Some(b"/tmp/raw\xff")),
            ("file:///tmp/bad%2", None),
            ("file://server/share/x", None),
            ("https://example.com/x", None),
            ("file:relative", None),
        ];
        for (uri, expected) in cases {
            let expected = expected.map(|bytes| {
                use std::os::unix::ffi::OsStrExt;
                Path::new(std::ffi::OsStr::from_bytes(bytes)).to_path_buf()
            });
            assert_eq!(file_path(uri), expected, "{uri}");
        }
    }

    #[test]
    fn only_the_bus_saying_the_asked_owner_left_is_a_departure() {
        let notice = |sender: &str, name: &str, old: &str| {
            zbus::Message::signal(
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus",
                "NameOwnerChanged",
            )
            .sender(sender)
            .build(&(name, old, ""))
            .expect("the notice is well formed")
        };
        let cases = [
            ("org.freedesktop.DBus", super::DESTINATION, ":1.7", true),
            // Another client sends the bus's words to this connection.
            (":1.9", super::DESTINATION, ":1.7", false),
            // A notice about an earlier owner, or another name.
            ("org.freedesktop.DBus", super::DESTINATION, ":1.3", false),
            ("org.freedesktop.DBus", "org.example.Other", ":1.7", false),
        ];
        for (sender, name, old, left) in cases {
            assert_eq!(
                super::owner_left(&notice(sender, name, old), super::DESTINATION, ":1.7"),
                left,
                "{sender} says {old} left {name}"
            );
        }
    }
}
