//! The Linux provider of secrets end to end, against a stand-in Secret Service
//! on a private bus: where a secret goes, what a locked collection asks, and
//! what is answered when the user says no, the service leaves or the UI
//! runtime ends.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use flui_foundation::sync::CrossThreadMutex;
use flui_platform::UnsupportedReason;
use flui_platform::capability::Completion;
use flui_system::secrets::{SecretBytes, SecretCapability, SecretError, SecretName, Secrets};
use flui_system::testing::PortalOnBus;
use flui_testing::host::HeadlessHost;
use zbus::{OwnedObjectPath, OwnedVariant, Variant};

use crate::portal::{PrivateBus, pump_until, settle};
use crate::{acquire, outcome_slot};

const SERVICE: &str = "/org/freedesktop/secrets";
const DEFAULT: &str = "/org/freedesktop/secrets/collection/login";
const SESSION: SecretName = SecretName::from_static("session");

type Attributes = HashMap<String, String>;
/// A secret on the bus: its session, parameters, value and content type.
type Wire = (OwnedObjectPath, Vec<u8>, Vec<u8>, String);

/// What the user says to a question.
#[derive(Clone, Copy, Default)]
enum User {
    #[default]
    Allows,
    Dismisses,
    /// Yes, and the collection stays locked all the same.
    AllowsInVain,
    /// Nothing: the question stays.
    IsAway,
}

#[derive(Default)]
struct Keyring {
    /// Whether the collection asks for its password.
    locked: bool,
    /// Whether a search leaves out what is locked, as `KeePassXC` does.
    hides_locked: bool,
    /// Whether the user has a default collection.
    made: bool,
    user: User,
    /// The items, by their number.
    items: Vec<(u32, Attributes, Vec<u8>)>,
    next: u32,
}

#[derive(Default)]
struct Shared {
    keyring: CrossThreadMutex<Keyring>,
    /// The questions shown to the user, and those taken down.
    asked: AtomicUsize,
    taken_down: AtomicUsize,
    /// The sessions open now.
    sessions: AtomicUsize,
}

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.freedesktop.Secret.Error")]
enum Refusal {
    #[zbus(error)]
    ZBus(zbus::Error),
    IsLocked(String),
}

/// Serve `object` at `path`, once.
async fn serve(
    server: &zbus::ObjectServer,
    path: &str,
    object: impl zbus::object_server::Interface,
) {
    server.at(path, object).await.expect("served");
}

fn path(text: &str) -> OwnedObjectPath {
    OwnedObjectPath::try_from(text).expect("a path")
}

fn item_path(number: u32) -> String {
    format!("{DEFAULT}/{number}")
}

/// What a question does once the user allows it, and what it answers then.
#[derive(Clone, Copy)]
enum Question {
    Unlock,
    MakeCollection,
}

struct Prompt(Arc<Shared>, Question);

#[zbus::interface(name = "org.freedesktop.Secret.Prompt")]
impl Prompt {
    async fn prompt(
        &self,
        #[zbus(connection)] connection: &zbus::Connection,
        #[zbus(header)] header: zbus::message::Header<'_>,
        window: String,
    ) {
        assert_eq!(window, "", "no window is named to the service");
        self.0.asked.fetch_add(1, Ordering::SeqCst);
        let user = self.0.keyring.lock().user;
        let dismissed = match user {
            User::Allows | User::AllowsInVain => false,
            User::Dismisses => true,
            User::IsAway => return,
        };
        let mut answer = Variant::from("");
        if matches!(user, User::AllowsInVain) {
            answer = Variant::from(Vec::<OwnedObjectPath>::new());
        } else if !dismissed {
            let mut keyring = self.0.keyring.lock();
            keyring.locked = false;
            answer = match self.1 {
                Question::Unlock => Variant::from(vec![path(DEFAULT)]),
                Question::MakeCollection => {
                    keyring.made = true;
                    Variant::from(path(DEFAULT))
                }
            };
        }
        let at = header.path().expect("a call has a path").to_owned();
        connection
            .emit_signal(
                None::<&str>,
                at,
                "org.freedesktop.Secret.Prompt",
                "Completed",
                &(dismissed, answer),
            )
            .await
            .expect("sent");
    }

    fn dismiss(&self) {
        self.0.taken_down.fetch_add(1, Ordering::SeqCst);
    }
}

struct Session(Arc<Shared>);

#[zbus::interface(name = "org.freedesktop.Secret.Session")]
impl Session {
    fn close(&self) {
        self.0.sessions.fetch_sub(1, Ordering::SeqCst);
    }
}

struct Service(Arc<Shared>);

impl Service {
    async fn question(&self, server: &zbus::ObjectServer, question: Question) -> OwnedObjectPath {
        let number = self.0.asked.load(Ordering::SeqCst);
        let at = format!("{SERVICE}/prompt/p{number}");
        serve(server, &at, Prompt(Arc::clone(&self.0), question)).await;
        path(&at)
    }
}

#[zbus::interface(name = "org.freedesktop.Secret.Service")]
impl Service {
    #[zbus(out_args("output", "result"))]
    async fn open_session(
        &self,
        #[zbus(object_server)] server: &zbus::ObjectServer,
        algorithm: String,
        input: OwnedVariant,
    ) -> (OwnedVariant, OwnedObjectPath) {
        assert_eq!(algorithm, "plain");
        assert_eq!(input.downcast_ref::<&str>().ok(), Some(""));
        self.0.sessions.fetch_add(1, Ordering::SeqCst);
        let at = format!("{SERVICE}/session/s");
        let _ = server.at(at.as_str(), Session(Arc::clone(&self.0))).await;
        let nothing = OwnedVariant::try_from(Variant::from("")).expect("text");
        (nothing, path(&at))
    }

    #[zbus(out_args("unlocked", "locked"))]
    fn search_items(&self, attributes: Attributes) -> (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>) {
        let keyring = self.0.keyring.lock();
        let found = keyring
            .items
            .iter()
            .filter(|(_, of, _)| {
                attributes
                    .iter()
                    .all(|(key, value)| of.get(key) == Some(value))
            })
            .map(|(number, ..)| path(&item_path(*number)))
            .collect();
        if keyring.locked && keyring.hides_locked {
            (Vec::new(), Vec::new())
        } else if keyring.locked {
            (Vec::new(), found)
        } else {
            (found, Vec::new())
        }
    }

    #[zbus(out_args("unlocked", "prompt"))]
    async fn unlock(
        &self,
        #[zbus(object_server)] server: &zbus::ObjectServer,
        objects: Vec<OwnedObjectPath>,
    ) -> (Vec<OwnedObjectPath>, OwnedObjectPath) {
        let locked = self.0.keyring.lock().locked;
        if locked {
            (Vec::new(), self.question(server, Question::Unlock).await)
        } else {
            (objects, path("/"))
        }
    }

    fn read_alias(&self, name: String) -> OwnedObjectPath {
        assert_eq!(name, "default");
        let made = self.0.keyring.lock().made;
        path(if made { DEFAULT } else { "/" })
    }

    #[zbus(out_args("collection", "prompt"))]
    async fn create_collection(
        &self,
        #[zbus(object_server)] server: &zbus::ObjectServer,
        properties: HashMap<String, OwnedVariant>,
        alias: String,
    ) -> (OwnedObjectPath, OwnedObjectPath) {
        assert_eq!(alias, "default");
        assert!(properties.contains_key("org.freedesktop.Secret.Collection.Label"));
        (
            path("/"),
            self.question(server, Question::MakeCollection).await,
        )
    }
}

struct Collection(Arc<Shared>);

#[zbus::interface(name = "org.freedesktop.Secret.Collection")]
impl Collection {
    #[zbus(out_args("item", "prompt"))]
    async fn create_item(
        &self,
        #[zbus(object_server)] server: &zbus::ObjectServer,
        properties: HashMap<String, OwnedVariant>,
        secret: Wire,
        replace: bool,
    ) -> Result<(OwnedObjectPath, OwnedObjectPath), Refusal> {
        assert!(replace);
        assert!(properties.contains_key("org.freedesktop.Secret.Item.Label"));
        let attributes = properties["org.freedesktop.Secret.Item.Attributes"].clone();
        let attributes = Attributes::try_from(attributes).expect("a{ss}");
        let number = {
            let mut keyring = self.0.keyring.lock();
            if keyring.locked {
                return Err(Refusal::IsLocked("the collection is locked".into()));
            }
            keyring.next += 1;
            let number = keyring.next;
            keyring.items.push((number, attributes, secret.2));
            number
        };
        let at = item_path(number);
        serve(server, &at, Item(Arc::clone(&self.0), number)).await;
        Ok((path(&at), path("/")))
    }
}

struct Item(Arc<Shared>, u32);

impl Item {
    fn with<T>(&self, act: impl FnOnce(&mut Vec<u8>) -> T) -> Result<T, Refusal> {
        let mut keyring = self.0.keyring.lock();
        if keyring.locked {
            return Err(Refusal::IsLocked("the item is locked".into()));
        }
        let item = keyring.items.iter_mut().find(|item| item.0 == self.1);
        Ok(act(&mut item.expect("the item is there").2))
    }
}

#[zbus::interface(name = "org.freedesktop.Secret.Item")]
impl Item {
    fn get_secret(&self, session: OwnedObjectPath) -> Result<(Wire,), Refusal> {
        let value = self.with(|value| value.clone())?;
        Ok(((session, Vec::new(), value, "text/plain".into()),))
    }

    fn set_secret(&self, secret: Wire) -> Result<(), Refusal> {
        self.with(|value| *value = secret.2)
    }

    async fn delete(
        &self,
        #[zbus(object_server)] server: &zbus::ObjectServer,
    ) -> Result<OwnedObjectPath, Refusal> {
        self.with(|_| ())?;
        self.0.keyring.lock().items.retain(|item| item.0 != self.1);
        let _ = server.remove::<Self, _>(item_path(self.1).as_str()).await;
        Ok(path("/"))
    }
}

/// The stand-in on a bus of its own, and an application on that bus.
struct Desk {
    host: HeadlessHost,
    secrets: Secrets,
    shared: Arc<Shared>,
    server: Option<zbus::Connection>,
    _bus: PrivateBus,
}

impl Desk {
    fn with(keyring: Keyring) -> Self {
        let bus = PrivateBus::start();
        let shared = Arc::new(Shared {
            keyring: CrossThreadMutex::new(keyring),
            ..Shared::default()
        });
        let server = zruntime::block_on(
            zbus::connection::Builder::address(bus.address.as_str())
                .name("org.freedesktop.secrets")
                .serve_at(SERVICE, Service(Arc::clone(&shared)))
                .serve_at(DEFAULT, Collection(Arc::clone(&shared)))
                .build(),
        )
        .expect("the stand-in owns the service's name");
        let plugin = PortalOnBus::new(bus.address.as_str()).app_id("com.example.notes");
        let (host, secrets) = acquire::<SecretCapability>(&plugin);
        Self {
            host,
            secrets: secrets.expect("provided to an application with an id"),
            shared,
            server: Some(server),
            _bus: bus,
        }
    }

    fn done<T: 'static>(
        &mut self,
        pending: Completion<Result<T, SecretError>>,
    ) -> Result<T, SecretError> {
        settle(&mut self.host, pending).expect("answered")
    }

    fn read(&mut self) -> Result<Option<Vec<u8>>, SecretError> {
        let read = self.secrets.read(&SESSION);
        let secret = self.done(read)?;
        Ok(secret.map(|secret| secret.expose().to_vec()))
    }

    fn write(&mut self, value: &str) -> Result<(), SecretError> {
        let written = self.secrets.write(&SESSION, value.to_owned());
        self.done(written)
    }

    fn remove(&mut self) -> Result<(), SecretError> {
        let removed = self.secrets.remove(&SESSION);
        self.done(removed)
    }

    fn asked(&self) -> usize {
        self.shared.asked.load(Ordering::SeqCst)
    }

    fn user(&self, user: User) {
        self.shared.keyring.lock().user = user;
    }
}

fn unlocked() -> Keyring {
    Keyring {
        made: true,
        ..Keyring::default()
    }
}

/// Another application's secret of the same name.
fn theirs() -> (u32, Attributes, Vec<u8>) {
    let attributes = [
        ("xdg:schema", "dev.flui.Secret"),
        ("application", "com.example.other"),
        ("name", "session"),
    ];
    let attributes = attributes.map(|(key, value)| (key.to_owned(), value.to_owned()));
    (77, Attributes::from(attributes), b"theirs".to_vec())
}

/// A secret is one item of the default collection, written in place, found by
/// the application's id and its name, and removed without touching another
/// application's.
#[test]
fn a_secret_is_one_item_of_the_users_collection() {
    let mut desk = Desk::with(Keyring {
        items: vec![theirs()],
        ..unlocked()
    });
    assert_eq!(desk.read(), Ok(None));
    assert_eq!(desk.write("token"), Ok(()));
    assert_eq!(desk.read(), Ok(Some(b"token".to_vec())));
    assert_eq!(desk.write("next"), Ok(()));
    assert_eq!(desk.read(), Ok(Some(b"next".to_vec())));
    {
        let keyring = desk.shared.keyring.lock();
        assert_eq!(keyring.items.len(), 2, "written in place");
        let attributes = &keyring.items[1].1;
        assert_eq!(attributes["application"], "com.example.notes");
        assert_eq!(attributes["name"], "session");
        assert_eq!(attributes["xdg:schema"], "dev.flui.Secret");
    }
    assert_eq!(desk.remove(), Ok(()));
    assert_eq!(desk.remove(), Ok(()), "removed already");
    assert_eq!(desk.read(), Ok(None));
    assert_eq!(desk.shared.keyring.lock().items, [theirs()]);
    assert_eq!(desk.asked(), 0, "nothing was asked of the user");
    let shared = Arc::clone(&desk.shared);
    pump_until(&mut desk.host, "every session is closed", || {
        shared.sessions.load(Ordering::SeqCst) == 0
    });
}

/// A locked collection asks the user once, for whatever comes first, and a
/// user who says no is told apart from a secret that is not there.
#[test]
fn a_locked_collection_is_unlocked_by_the_user() {
    locked_collection(false);
}

/// The same where a search says nothing of what is locked.
#[test]
fn a_collection_that_hides_what_is_locked_is_unlocked_first() {
    locked_collection(true);
}

fn locked_collection(hides_locked: bool) {
    let mut desk = Desk::with(Keyring {
        hides_locked,
        ..unlocked()
    });
    assert_eq!(desk.write("token"), Ok(()));
    desk.shared.keyring.lock().locked = true;
    desk.user(User::Dismisses);
    assert_eq!(desk.read(), Err(SecretError::Locked));
    assert_eq!(desk.write("next"), Err(SecretError::Locked));
    assert_eq!(desk.remove(), Err(SecretError::Locked));
    let other = desk
        .secrets
        .write(&SecretName::from_static("other"), "new".to_owned());
    assert_eq!(desk.done(other), Err(SecretError::Locked));
    assert_eq!(desk.asked(), 4);
    desk.user(User::AllowsInVain);
    assert_eq!(desk.read(), Err(SecretError::Locked), "nothing was opened");

    desk.user(User::Allows);
    assert_eq!(
        desk.read(),
        Ok(Some(b"token".to_vec())),
        "it is still there"
    );
    assert_eq!(desk.remove(), Ok(()));
    assert_eq!(desk.asked(), 6, "asked once");
}

/// A user without a collection gets the default one, once they agree.
#[test]
fn the_first_secret_of_a_user_makes_their_collection() {
    let mut desk = Desk::with(Keyring::default());
    desk.user(User::Dismisses);
    assert_eq!(desk.write("token"), Err(SecretError::Locked));
    desk.user(User::Allows);
    assert_eq!(desk.write("token"), Ok(()));
    assert_eq!(desk.read(), Ok(Some(b"token".to_vec())));
    assert_eq!(desk.asked(), 2);
}

/// Requests behind a question wait for it in their order; the service leaving
/// the bus answers them all, and the UI runtime ending takes the question
/// down.
#[test]
fn a_question_nobody_answers_ends_with_the_service_or_the_runtime() {
    let mut desk = Desk::with(unlocked());
    assert_eq!(desk.write("token"), Ok(()));
    desk.shared.keyring.lock().locked = true;
    desk.user(User::IsAway);
    let first = desk.secrets.read(&SESSION);
    let second = desk.secrets.read(&SESSION);
    let shared = Arc::clone(&desk.shared);
    pump_until(&mut desk.host, "a question", || {
        shared.asked.load(Ordering::SeqCst) == 1
    });
    drop(desk.server.take());
    for read in [first, second] {
        let answer = desk.done(read).map(|_: Option<SecretBytes>| ());
        assert!(
            matches!(answer, Err(SecretError::Unsupported(why)) if why.reason == UnsupportedReason::Unavailable),
            "{answer:?}"
        );
    }

    let mut desk = Desk::with(Keyring {
        user: User::IsAway,
        ..Keyring::default()
    });
    let slot = outcome_slot::<()>();
    let heard = std::rc::Rc::clone(&slot);
    desk.secrets
        .write(&SESSION, "token".to_owned())
        .on_complete(move |_| *heard.borrow_mut() = Some(()));
    let _behind = [
        desk.secrets.write(&SESSION, "next".to_owned()),
        desk.secrets.write(&SESSION, "last".to_owned()),
    ];
    let shared = Arc::clone(&desk.shared);
    pump_until(&mut desk.host, "a question", || {
        shared.asked.load(Ordering::SeqCst) == 1
    });
    let Desk {
        host,
        secrets,
        server: _server,
        _bus,
        ..
    } = desk;
    drop((secrets, host));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    // The question shown, and those of the requests behind it.
    while shared.taken_down.load(Ordering::SeqCst) < 3 {
        assert!(std::time::Instant::now() < deadline, "a question stays");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(
        shared.asked.load(Ordering::SeqCst),
        1,
        "nobody is asked after the runtime ended"
    );
}

/// Without the service every request says that it is not there, and an
/// application without an id, whose secrets nothing would tell from another's,
/// is refused the handle.
#[test]
fn no_service_and_no_application_id_are_refusals() {
    let bus = PrivateBus::start();
    let unnamed = PortalOnBus::new(bus.address.as_str());
    let (_host, refused) = acquire::<SecretCapability>(&unnamed);
    let refused = refused.expect_err("no id");
    assert!(matches!(
        refused.reason,
        UnsupportedReason::NotDeclared { .. }
    ));

    let named = PortalOnBus::new(bus.address.as_str()).app_id("com.example.notes");
    let (mut host, secrets) = acquire::<SecretCapability>(&named);
    let read = secrets.expect("provided").read(&SESSION);
    let answer = settle(&mut host, read).expect("answered").map(|_| ());
    assert!(
        matches!(answer, Err(SecretError::Unsupported(why)) if why.is_retryable()),
        "{answer:?}"
    );
}
