//! Small secrets the operating system keeps for the application: a session
//! token, a password, a key.
//!
//! A widget acquires [`Secrets`] through
//! `ctx.capability::<SecretCapability>()` and reads, writes or removes a value
//! by its [`SecretName`]. The system keeps it encrypted under a key of the
//! user's, apart from the application's other data: the Keychain on Apple
//! systems, the Android Keystore's key over a file the backup skips, the data
//! protection of the user's Windows account, the Secret Service on Linux.
//!
//! ```no_run
//! use flui_system::secrets::{SecretBytes, SecretName, Secrets};
//!
//! const SESSION: SecretName = SecretName::from_static("session");
//!
//! fn signed_in(secrets: &Secrets, token: String) {
//!     secrets
//!         .write(&SESSION, SecretBytes::from(token))
//!         .on_complete(|kept| match kept {
//!             Ok(Ok(())) => {}
//!             other => eprintln!("the user signs in again next time: {other:?}"),
//!         });
//! }
//! ```
//!
//! What is stored belongs to this user, and nothing here sends it to another
//! device. On iOS and Android a backup cannot either, nor on Windows, where a
//! copied file does not open unless a domain roams its users' keys; on Linux,
//! and on macOS for an application without an application identifier in its
//! signature, the user's keyring is a file that opens elsewhere with their
//! password. Requests of one UI runtime are
//! answered in the order they are made, so a read after a write reads what was
//! written. A value the system can no longer open is reported as
//! [`SecretError::Unreadable`] and is never deleted for the application.

use std::borrow::Cow;
use std::{fmt, rc::Rc};

use flui_platform::capability::{
    Capability, Completion, CompletionSource, ProviderContext, Resolver,
};
use flui_platform::{SystemFailure, Unsupported};

mod bytes;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod lane;
#[cfg(any(test, windows, target_os = "android"))]
#[cfg_attr(
    target_arch = "wasm32",
    expect(dead_code, reason = "no page keeps files")
)]
pub(crate) mod sealed;

pub use bytes::SecretBytes;

/// The secrets capability: `ctx.capability::<SecretCapability>()` hands out
/// [`Secrets`].
#[derive(Debug)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a capability marker has no values; it is only ever named"
)]
pub enum SecretCapability {}

impl Capability for SecretCapability {
    type Handle = Secrets;
    const NAME: &'static str = "secrets";
}

/// The name of a stored secret: lower-case ASCII letters, digits, `.`, `_` and
/// `-`, starting with a letter or a digit, at most 64 bytes.
///
/// A fixed name is a constant, checked as it compiles; a name made at run time
/// (one per account) goes through [`try_new`](Self::try_new). The name itself
/// is not secret: the system shows it to the user and may log it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SecretName(Cow<'static, str>);

/// Why a text is not a [`SecretName`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct InvalidSecretName(&'static str);

impl SecretName {
    /// The longest name, in bytes.
    pub const MAX_LEN: usize = 64;

    /// The name `name`, checked where the constant is compiled.
    ///
    /// ```
    /// use flui_system::secrets::SecretName;
    ///
    /// const SESSION: SecretName = SecretName::from_static("session");
    /// assert_eq!(SESSION.as_str(), "session");
    /// ```
    ///
    /// # Panics
    ///
    /// If `name` breaks the rules on [`SecretName`]; in a `const` that is a
    /// compile error.
    #[must_use]
    pub const fn from_static(name: &'static str) -> Self {
        if let Err(InvalidSecretName(reason)) = validate(name.as_bytes()) {
            panic!("{}", reason);
        }
        Self(Cow::Borrowed(name))
    }

    /// The name `name`, made at run time.
    ///
    /// ```
    /// use flui_system::secrets::SecretName;
    ///
    /// assert!(SecretName::try_new(format!("account-{}.token", 7)).is_ok());
    /// assert!(SecretName::try_new("../session").is_err());
    /// ```
    ///
    /// # Errors
    ///
    /// The first rule `name` breaks.
    pub fn try_new(name: impl Into<String>) -> Result<Self, InvalidSecretName> {
        let name = name.into();
        validate(name.as_bytes())?;
        Ok(Self(Cow::Owned(name)))
    }

    /// The name's text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

const fn validate(name: &[u8]) -> Result<(), InvalidSecretName> {
    if name.is_empty() {
        return Err(InvalidSecretName("a secret's name must not be empty"));
    }
    if name.len() > SecretName::MAX_LEN {
        return Err(InvalidSecretName(
            "a secret's name must be at most 64 bytes",
        ));
    }
    if !matches!(name[0], b'a'..=b'z' | b'0'..=b'9') {
        return Err(InvalidSecretName(
            "a secret's name must start with a lower-case ASCII letter or a digit",
        ));
    }
    let mut index = 1;
    while index < name.len() {
        if !matches!(name[index], b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'-') {
            return Err(InvalidSecretName(
                "a secret's name may hold only lower-case ASCII letters, digits, `.`, `_` and `-`",
            ));
        }
        index += 1;
    }
    Ok(())
}

/// Why a request to the store gave no answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SecretError {
    /// The secret is longer than [`SecretBytes::MAX_LEN`]; the system was not
    /// asked, and what was stored under the name stays.
    #[error("the secret is {len} bytes long, more than the 65536 the store takes")]
    TooLong {
        /// How long it is, in bytes.
        len: usize,
    },
    /// The user's store is locked and was not unlocked: the user dismissed the
    /// question, or the device has not been unlocked since it started. The
    /// secret is still there.
    #[error("the store is locked")]
    Locked,
    /// A value is stored under the name, and the system can no longer open it:
    /// its key is gone (a device restored from a backup, a reset password) or
    /// the value is damaged. It stays until the application writes the name
    /// anew or removes it.
    #[error("the stored secret can no longer be opened")]
    Unreadable,
    /// The store is not here (no Secret Service on the bus), or takes no more
    /// requests now, as the [`Unsupported`] says.
    #[error("the store is not available: {0}")]
    Unsupported(#[from] Unsupported),
    /// The system failed in a way the handle does not name.
    #[error("the system failed: {0}")]
    Failed(#[from] SystemFailure),
}

/// What a read answers: the secret, or `None` when there is none.
pub type SecretRead = Result<Option<SecretBytes>, SecretError>;

/// What a write or a removal answers.
pub type SecretChange = Result<(), SecretError>;

/// The system's store as [`Secrets`] reaches it.
///
/// Owner-local. It answers each request through its [`Resolver`] when the
/// system does, never calling back into the handle, and in the order it was
/// asked.
pub trait SecretBackend: 'static {
    /// Read the secret `name`.
    fn read(&self, name: SecretName, answer: Resolver<SecretRead>);
    /// Store `secret` under `name` in place of what is there.
    fn write(&self, name: SecretName, secret: SecretBytes, answer: Resolver<SecretChange>);
    /// Remove the secret `name`; one that is not there is removed already.
    fn remove(&self, name: SecretName, answer: Resolver<SecretChange>);
}

/// Widget-facing secrets.
///
/// Owner-thread (`!Send`), cheap to clone. An answer settles at an owner turn
/// after the system answers, never inside the call that asked. A request whose
/// [`Completion`] is dropped is carried out all the same.
#[derive(Clone)]
pub struct Secrets {
    backend: Rc<dyn SecretBackend>,
    completions: CompletionSource,
}

impl Secrets {
    /// A handle over `backend` for the acquisition `ctx`.
    pub fn new(backend: impl SecretBackend, ctx: &ProviderContext<'_>) -> Self {
        Self {
            backend: Rc::new(backend),
            completions: ctx.completions().clone(),
        }
    }

    /// Read the secret `name`, `None` when there is none.
    ///
    /// The system may ask the user to unlock their store, which this waits for.
    pub fn read(&self, name: &SecretName) -> Completion<SecretRead> {
        let (completion, answer) = self.completions.pending();
        self.backend.read(name.clone(), answer);
        completion
    }

    /// Store `secret` under `name` in place of what is there. The answer comes
    /// once the system has it: a process that ends sooner may lose it. One
    /// longer than [`SecretBytes::MAX_LEN`] answers [`SecretError::TooLong`]
    /// without asking the system.
    pub fn write(
        &self,
        name: &SecretName,
        secret: impl Into<SecretBytes>,
    ) -> Completion<SecretChange> {
        let (completion, answer) = self.completions.pending();
        let secret = secret.into();
        let len = secret.expose().len();
        if len > SecretBytes::MAX_LEN {
            // The owner retiring first leaves nothing waiting.
            let _ = answer.resolve(Err(SecretError::TooLong { len }));
        } else {
            self.backend.write(name.clone(), secret, answer);
        }
        completion
    }

    /// Remove the secret `name`, one that can no longer be opened included.
    /// One that is not there is removed already.
    pub fn remove(&self, name: &SecretName) -> Completion<SecretChange> {
        let (completion, answer) = self.completions.pending();
        self.backend.remove(name.clone(), answer);
        completion
    }
}

impl fmt::Debug for Secrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Secrets").finish_non_exhaustive()
    }
}
