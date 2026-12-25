//! The user's secrets as the Secret Service keeps them
//! (`org.freedesktop.secrets`: GNOME Keyring, KDE Wallet, `KeePassXC`).
//!
//! It is no portal: the calls go to the service on the session bus, on the
//! portal's connection and executor. A secret is an item found by its
//! attributes, the application's id and the secret's name, in whichever of the
//! user's collections it lies; a new one goes into the default collection,
//! made where the user has none. The service may ask the user, for the password
//! of a locked collection first of all: the lane waits for them, and the UI
//! runtime's retirement takes the question down.
//!
//! A secret crosses the session bus as it is (the `plain` algorithm): whoever
//! can watch this user's bus can ask the service for the secret itself.
//! Inside a Flatpak the service is there only where the manifest allows
//! `org.freedesktop.secrets`; without it the answer is that it is not.

use std::sync::Arc;

use flui_platform::{SystemFailure, Unsupported, UnsupportedReason};
use futures_util::future::{Either, select};
use futures_util::{FutureExt, StreamExt};
use zbus::{MatchRule, MessageStream, ObjectPath, OwnedObjectPath, OwnedVariant, Variant};

use super::{AppName, Bus, PortalError, Vardict, request};
use crate::secrets::lane::SecretStore;
use crate::secrets::{SecretBytes, SecretChange, SecretError, SecretName, SecretRead};

const DESTINATION: &str = "org.freedesktop.secrets";
const PATH: &str = "/org/freedesktop/secrets";
const SERVICE: &str = "org.freedesktop.Secret.Service";
const COLLECTION: &str = "org.freedesktop.Secret.Collection";
const ITEM: &str = "org.freedesktop.Secret.Item";
const PROMPT: &str = "org.freedesktop.Secret.Prompt";
const SESSION: &str = "org.freedesktop.Secret.Session";
const IS_LOCKED: &str = "org.freedesktop.Secret.Error.IsLocked";

/// What the items are marked with, so that another program's item with the
/// same attributes is not taken for one.
const SCHEMA: &str = "dev.flui.Secret";

/// The path the service answers for "no object": no prompt, no collection.
const NONE: &str = "/";

/// A secret on the bus: its session, the algorithm's parameters, the value and
/// its content type.
type Wire<P, V> = (P, Vec<u8>, V, String);

/// The Secret Service on the bus, for the application `app`.
pub(super) struct SecretService {
    bus: Arc<Bus>,
    app: AppName,
}

impl SecretService {
    pub(super) fn new(bus: Arc<Bus>, app: AppName) -> Self {
        Self { bus, app }
    }

    fn attributes<'a>(&'a self, name: &'a SecretName) -> Vardict<&'static str, &'a str> {
        Vardict::from([
            ("xdg:schema", SCHEMA),
            ("application", self.app.as_str()),
            ("name", name.as_str()),
        ])
    }
}

impl SecretStore for SecretService {
    async fn read(&self, name: &SecretName) -> SecretRead {
        let service = Service::reach(&self.bus).await?;
        service.unlocked_default().await?;
        let Some(item) = service.find(&self.attributes(name)).await? else {
            return Ok(None);
        };
        let session = service.open_session().await?;
        let reply = service.call(&item, ITEM, "GetSecret", &(&session,)).await;
        service.close_session(&session).await;
        let body = reply?.body();
        let ((_, _, value, _),) = body
            .deserialize::<(Wire<OwnedObjectPath, Vec<u8>>,)>()
            .map_err(failed)?;
        Ok(Some(value.into()))
    }

    async fn write(&self, name: &SecretName, secret: &SecretBytes) -> SecretChange {
        let service = Service::reach(&self.bus).await?;
        let attributes = self.attributes(name);
        let default = service.unlocked_default().await?;
        let item = service.find(&attributes).await?;
        let collection = match (&item, default) {
            (Some(_), _) => None,
            (None, Some(default)) => Some(default),
            (None, None) => Some(service.make_default().await?),
        };
        let session = service.open_session().await?;
        let value: Wire<&ObjectPath<'_>, &[u8]> = (
            &session,
            Vec::new(),
            secret.expose(),
            "application/octet-stream".to_owned(),
        );
        let written = match (item, collection) {
            (Some(item), _) => service
                .call(&item, ITEM, "SetSecret", &(value,))
                .await
                .map(drop),
            (None, Some(collection)) => {
                let label = format!("{}: {}", self.app.as_str(), name.as_str());
                let properties = Vardict::from([
                    ("org.freedesktop.Secret.Item.Label", Variant::from(label)),
                    (
                        "org.freedesktop.Secret.Item.Attributes",
                        Variant::from(attributes),
                    ),
                ]);
                service
                    .made(
                        &collection,
                        COLLECTION,
                        "CreateItem",
                        &(properties, value, true),
                    )
                    .await
                    .map(drop)
            }
            (None, None) => unreachable!("BUG: a collection was asked for where no item is"),
        };
        service.close_session(&session).await;
        written
    }

    async fn remove(&self, name: &SecretName) -> SecretChange {
        let service = Service::reach(&self.bus).await?;
        service.unlocked_default().await?;
        let (unlocked, locked) = service.search(&self.attributes(name)).await?;
        for item in &locked {
            service.unlock(item).await?;
        }
        for item in unlocked.iter().chain(&locked) {
            let reply = service.call(item, ITEM, "Delete", &()).await?;
            let prompt = reply
                .body()
                .deserialize::<OwnedObjectPath>()
                .map_err(failed)?;
            service.answer_to(&prompt).await?;
        }
        Ok(())
    }
}

/// The service as one request reaches it: the connection and the unique name
/// that owns [`DESTINATION`] now.
struct Service<'a> {
    bus: &'a Bus,
    connection: zbus::Connection,
    owner: zbus::names::OwnedUniqueName,
}

impl<'a> Service<'a> {
    async fn reach(bus: &'a Bus) -> Result<Self, SecretError> {
        let connection = bus.connection().await?;
        let driver = zbus::fdo::DBusProxy::new(&connection)
            .await
            .map_err(failed)?;
        let owner = request::owner(&driver, DESTINATION).await?;
        Ok(Self {
            bus,
            connection,
            owner,
        })
    }

    async fn call<B>(
        &self,
        path: &ObjectPath<'_>,
        interface: &'static str,
        method: &'static str,
        body: &B,
    ) -> Result<zbus::Message, SecretError>
    where
        B: serde::Serialize + zbus::DynamicType + Sync,
    {
        self.connection
            .call_method(
                Some(self.owner.as_str()),
                path,
                Some(interface),
                method,
                body,
            )
            .await
            .map_err(failed)
    }

    /// The object `method` makes, which it answers at once or once the user
    /// allowed it.
    async fn made<B>(
        &self,
        path: &ObjectPath<'_>,
        interface: &'static str,
        method: &'static str,
        body: &B,
    ) -> Result<OwnedObjectPath, SecretError>
    where
        B: serde::Serialize + zbus::DynamicType + Sync,
    {
        let reply = self.call(path, interface, method, body).await?;
        let (made, prompt) = reply
            .body()
            .deserialize::<(OwnedObjectPath, OwnedObjectPath)>()
            .map_err(failed)?;
        match self.answer_to(&prompt).await? {
            Some(answer) => OwnedObjectPath::try_from(answer).map_err(|_| malformed()),
            None if made.as_str() == NONE => Err(malformed()),
            None => Ok(made),
        }
    }

    /// The items with `attributes`: the unlocked ones, then the locked ones.
    async fn search(
        &self,
        attributes: &Vardict<&'static str, &str>,
    ) -> Result<(Vec<OwnedObjectPath>, Vec<OwnedObjectPath>), SecretError> {
        let reply = self
            .call(&service_path(), SERVICE, "SearchItems", &(attributes,))
            .await?;
        reply.body().deserialize().map_err(failed)
    }

    /// The item with `attributes`, unlocked.
    async fn find(
        &self,
        attributes: &Vardict<&'static str, &str>,
    ) -> Result<Option<OwnedObjectPath>, SecretError> {
        let (unlocked, locked) = self.search(attributes).await?;
        if let Some(item) = unlocked.into_iter().next() {
            return Ok(Some(item));
        }
        let Some(item) = locked.into_iter().next() else {
            return Ok(None);
        };
        self.unlock(&item).await?;
        Ok(Some(item))
    }

    /// Unlock the item or the collection at `path`, which does nothing to one
    /// that is not locked.
    async fn unlock(&self, path: &OwnedObjectPath) -> Result<(), SecretError> {
        let reply = self
            .call(&service_path(), SERVICE, "Unlock", &(&[path][..],))
            .await?;
        let (unlocked, prompt) = reply
            .body()
            .deserialize::<(Vec<OwnedObjectPath>, OwnedObjectPath)>()
            .map_err(failed)?;
        // What the user agreed to may still open nothing, which the service
        // says by an empty list.
        let is_open = match self.answer_to(&prompt).await? {
            Some(answer) => {
                Vec::<OwnedObjectPath>::try_from(answer).map_or(true, |opened| !opened.is_empty())
            }
            None => !unlocked.is_empty(),
        };
        if is_open {
            Ok(())
        } else {
            Err(SecretError::Locked)
        }
    }

    /// The user's default collection, unlocked, `None` where there is none.
    /// Every request unlocks it first: a search of `KeePassXC` leaves out what
    /// is locked, which would read as a secret that is not there.
    async fn unlocked_default(&self) -> Result<Option<OwnedObjectPath>, SecretError> {
        let reply = self
            .call(&service_path(), SERVICE, "ReadAlias", &("default",))
            .await?;
        let collection = reply
            .body()
            .deserialize::<OwnedObjectPath>()
            .map_err(failed)?;
        if collection.as_str() == NONE {
            return Ok(None);
        }
        self.unlock(&collection).await?;
        Ok(Some(collection))
    }

    /// Make the user's default collection.
    async fn make_default(&self) -> Result<OwnedObjectPath, SecretError> {
        let properties = Vardict::from([(
            "org.freedesktop.Secret.Collection.Label",
            Variant::from("Login"),
        )]);
        self.made(
            &service_path(),
            SERVICE,
            "CreateCollection",
            &(properties, "default"),
        )
        .await
    }

    async fn open_session(&self) -> Result<OwnedObjectPath, SecretError> {
        let reply = self
            .call(
                &service_path(),
                SERVICE,
                "OpenSession",
                &("plain", Variant::from("")),
            )
            .await?;
        let (_, session) = reply
            .body()
            .deserialize::<(OwnedVariant, OwnedObjectPath)>()
            .map_err(failed)?;
        Ok(session)
    }

    /// Close `session`, waiting for no reply: the service closes it with the
    /// connection otherwise.
    async fn close_session(&self, session: &ObjectPath<'_>) {
        self.tell(session, SESSION, "Close").await;
    }

    async fn tell(&self, path: &ObjectPath<'_>, interface: &'static str, method: &'static str) {
        let message = zbus::Message::method_call(path, method)
            .destination(self.owner.as_str())
            .interface(interface)
            .with_flags(zbus::message::Flags::NO_REPLY_EXPECTED)
            .build(&());
        if let Ok(message) = message {
            let _ = self.connection.send(&message).await;
        }
    }

    /// Show the user the question at `prompt` and wait for their answer:
    /// `None` where there is no question, [`SecretError::Locked`] where they
    /// dismissed it or the UI runtime retired, which dismisses it.
    async fn answer_to(
        &self,
        prompt: &ObjectPath<'_>,
    ) -> Result<Option<OwnedVariant>, SecretError> {
        if prompt.as_str() == NONE {
            return Ok(None);
        }
        let mut departures = request::subscribe_departures(&self.connection, DESTINATION).await?;
        let rule = MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .sender(self.owner.as_str())
            .interface(PROMPT)
            .member("Completed")
            .path(prompt)
            .build()
            .map_err(failed)?;
        let mut answers = MessageStream::for_match_rule(rule, &self.connection, None)
            .await
            .map_err(failed)?;
        // Requests that waited behind a question outlive the runtime: they
        // ask nobody.
        if self.bus.retired().now_or_never().is_some() {
            self.tell(prompt, PROMPT, "Dismiss").await;
            return Err(SecretError::Locked);
        }
        // The question names no window: the service places it.
        self.call(prompt, PROMPT, "Prompt", &("",)).await?;

        let departed = std::pin::pin!(request::departure(
            &mut departures,
            DESTINATION,
            self.owner.as_str()
        ));
        let retired = std::pin::pin!(self.bus.retired());
        let answer = match select(answers.next(), select(departed, retired)).await {
            Either::Left((answer, _)) => answer
                .ok_or(SecretError::Failed(SystemFailure::Bus))?
                .map_err(failed)?,
            Either::Right((Either::Left(_), _)) => {
                return Err(Unsupported::new(UnsupportedReason::Unavailable).into());
            }
            Either::Right((Either::Right(_), _)) => {
                self.tell(prompt, PROMPT, "Dismiss").await;
                return Err(SecretError::Locked);
            }
        };
        let (dismissed, answer) = answer
            .body()
            .deserialize::<(bool, OwnedVariant)>()
            .map_err(failed)?;
        if dismissed {
            Err(SecretError::Locked)
        } else {
            Ok(Some(answer))
        }
    }
}

fn service_path() -> ObjectPath<'static> {
    ObjectPath::from_static_str_unchecked(PATH)
}

fn malformed() -> SecretError {
    SecretError::Failed(SystemFailure::MalformedAnswer)
}

fn failed(error: zbus::Error) -> SecretError {
    match &error {
        zbus::Error::MethodError(name, ..) if name.as_str() == IS_LOCKED => SecretError::Locked,
        _ => PortalError::from(error).into(),
    }
}

impl From<PortalError> for SecretError {
    fn from(error: PortalError) -> Self {
        match error {
            PortalError::Unsupported(unsupported) => Self::Unsupported(unsupported),
            PortalError::Failed(failure) => Self::Failed(failure),
        }
    }
}
