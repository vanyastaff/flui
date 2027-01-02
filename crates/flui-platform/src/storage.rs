//! The byte-storage capability: named values that outlive the process.
//!
//! A [`Storage`] keeps one byte value per [`StorageName`]. Reading is
//! asynchronous; publishing is accepted synchronously and written later, so a
//! frame never waits on a disk. Only bytes, versions and errors cross the
//! boundary to the thread that does the IO, which is why every future here is
//! `Send` while the documents built on it stay on the owner thread.
//!
//! Two names with the same text but different scopes are different values:
//! [`StorageName::from_static`] names data that follows the user between
//! machines, [`StorageName::machine_local`] names state that belongs to this
//! machine and this running instance (a session).

use std::future::Future;
use std::hash::{DefaultHasher, Hasher as _};
use std::pin::Pin;

use crate::Unsupported;

/// A store of named byte values that outlive the process.
///
/// Implementations answer on their own threads: the futures they return are
/// `Send` and may complete on whatever thread finished the IO. A caller on
/// the owner thread polls them inside a frame and never blocks on them.
pub trait Storage: Send + Sync + 'static {
    /// Read the value stored under `name`.
    ///
    /// A missing value is `Ok` with [`StoredValue::bytes`] `None` and
    /// [`StoredVersion::ABSENT`]. A value longer than `limit` bytes is refused
    /// with [`StorageError::TooLarge`] without being read whole.
    fn read(&self, name: &StorageName, limit: u64) -> StorageFuture<StoredValue>;

    /// Accept `bytes` as the latest value of `name` synchronously, before
    /// returning; the returned future resolves once that value is written.
    ///
    /// A previous value of the same name that was accepted but not yet
    /// started is replaced, and its future resolves to
    /// [`StorageError::Superseded`]. Under [`WriteMode::IfUnchanged`] the
    /// write is refused with [`StorageError::Conflict`] when the stored value
    /// is no longer the one the caller based its edit on.
    fn publish(
        &self,
        name: &StorageName,
        bytes: Vec<u8>,
        mode: WriteMode,
    ) -> StorageFuture<StoredVersion>;

    /// Copy the value stored under `name` to a new name beside it, and leave
    /// `name` as it is.
    ///
    /// The copy takes the first free name `<name>.corrupt-<n>`, counting `n`
    /// from 1, in the same scope; claiming it is atomic, so two copies never
    /// share a name. A [`StorageName`] cannot hold `.`, so no value is ever
    /// written over a copy. The copy is durable before the future resolves.
    /// [`CopiedAside::version`] is the version of the bytes copied: a write
    /// based on it replaces exactly what was kept.
    ///
    /// A copy keeps what the application could not read for a person to
    /// recover, before the application starts the value over.
    ///
    /// [`StorageError::NotFound`] when `name` holds no value.
    fn copy_aside(&self, name: &StorageName) -> StorageFuture<CopiedAside>;
}

/// What a [`Storage`] request resolves to: a `Send` future of `T` or a
/// [`StorageError`].
pub type StorageFuture<T> = Pin<Box<dyn Future<Output = Result<T, StorageError>> + Send + 'static>>;

/// Where a named value lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Scope {
    /// Data that follows the user between machines.
    Roaming,
    /// State that belongs to this machine and this running instance.
    MachineLocal,
}

/// The name of a stored value: lower-case ASCII letters, digits, `_` and
/// `-`, starting with a letter or digit, at most 64 bytes, and never a name
/// Windows reserves for a device (`con`, `prn`, `aux`, `nul`, `com0`–`com9`,
/// `lpt0`–`lpt9`).
///
/// The name is checked when it is made, and both constructors are `const`, so
/// a bad name in a constant is a compile error rather than a file that cannot
/// be written on some platform.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StorageName {
    name: &'static str,
    scope: Scope,
}

impl StorageName {
    /// The name of data that follows the user between machines: documents,
    /// settings.
    ///
    /// ```
    /// use flui_platform::StorageName;
    ///
    /// const NOTES: StorageName = StorageName::from_static("notes");
    /// ```
    ///
    /// Upper-case letters are refused:
    ///
    /// `tests/compile_fail/storage_name_refuses_upper_case.rs` pins the diagnostic (`tests/compile_fail.rs`).
    ///
    /// A name Windows reserves for a device is refused:
    ///
    /// `tests/compile_fail/storage_name_refuses_a_reserved_device_name.rs` pins the diagnostic (`tests/compile_fail.rs`).
    ///
    /// Changing only the name to a non-reserved one compiles:
    ///
    /// ```
    /// use flui_platform::StorageName;
    ///
    /// const CONSOLE: StorageName = StorageName::from_static("console");
    /// ```
    ///
    /// The empty name is refused:
    ///
    /// `tests/compile_fail/storage_name_refuses_the_empty_name.rs` pins the diagnostic (`tests/compile_fail.rs`).
    ///
    /// Changing only the name to a non-empty one compiles:
    ///
    /// ```
    /// use flui_platform::StorageName;
    ///
    /// const EMPTY: StorageName = StorageName::from_static("notes");
    /// ```
    ///
    /// A name longer than 64 bytes is refused:
    ///
    /// `tests/compile_fail/storage_name_refuses_a_long_name.rs` pins the diagnostic (`tests/compile_fail.rs`).
    ///
    /// Removing only the final byte keeps the name within the limit:
    ///
    /// ```
    /// use flui_platform::StorageName;
    ///
    /// const LONG: StorageName = StorageName::from_static(
    ///     "a123456789012345678901234567890123456789012345678901234567890123",
    /// );
    /// ```
    ///
    /// # Panics
    ///
    /// If `name` breaks the rules above; in a `const` that is a compile error.
    #[must_use]
    pub const fn from_static(name: &'static str) -> Self {
        Self::checked(name, Scope::Roaming)
    }

    /// The name of state that belongs to this machine and this running
    /// instance, such as a session (open screen, scroll position, draft): it
    /// is kept apart from [`from_static`](Self::from_static) data, so it is
    /// not carried to another machine with it.
    ///
    /// # Panics
    ///
    /// If `name` breaks the rules on [`StorageName`]; in a `const` that is a
    /// compile error.
    #[must_use]
    pub const fn machine_local(name: &'static str) -> Self {
        Self::checked(name, Scope::MachineLocal)
    }

    /// The name's text.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        self.name
    }

    /// Whether the value belongs to this machine (made by
    /// [`machine_local`](Self::machine_local)) rather than following the user
    /// between machines (made by [`from_static`](Self::from_static)). A
    /// [`Storage`] keeps the two in separate places, so equal text in the two
    /// scopes names two values.
    ///
    /// ```
    /// use flui_platform::StorageName;
    ///
    /// assert!(!StorageName::from_static("notes").is_machine_local());
    /// assert!(StorageName::machine_local("notes").is_machine_local());
    /// assert_ne!(StorageName::from_static("notes"), StorageName::machine_local("notes"));
    /// ```
    #[must_use]
    pub const fn is_machine_local(&self) -> bool {
        matches!(self.scope, Scope::MachineLocal)
    }

    const fn checked(name: &'static str, scope: Scope) -> Self {
        if let Err(reason) = validate(name.as_bytes()) {
            panic!("{}", reason);
        }
        Self { name, scope }
    }
}

/// The longest name, in bytes.
const MAX_NAME_LEN: usize = 64;

/// Why `name` is not a valid [`StorageName`], if it is not.
const fn validate(name: &[u8]) -> Result<(), &'static str> {
    if name.is_empty() {
        return Err("a storage name must not be empty");
    }
    if name.len() > MAX_NAME_LEN {
        return Err("a storage name must be at most 64 bytes");
    }
    if !matches!(name[0], b'a'..=b'z' | b'0'..=b'9') {
        return Err("a storage name must start with a lower-case ASCII letter or a digit");
    }
    let mut index = 1;
    while index < name.len() {
        if !matches!(name[index], b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-') {
            return Err(
                "a storage name may hold only lower-case ASCII letters, digits, `_` and `-`",
            );
        }
        index += 1;
    }
    if is_reserved_device(name) {
        return Err("a storage name must not be a name Windows reserves for a device");
    }
    Ok(())
}

/// Whether `name` is a device name Windows reserves in every directory.
const fn is_reserved_device(name: &[u8]) -> bool {
    match name {
        b"con" | b"prn" | b"aux" | b"nul" => true,
        [b'c', b'o', b'm', digit] | [b'l', b'p', b't', digit] => digit.is_ascii_digit(),
        _ => false,
    }
}

/// The name of the directory an application's stored values live in, under
/// each of the platform's data roots: ASCII letters, digits, `.`, `_` and `-`,
/// starting with a letter or digit, not ending with `.`, at most 255 bytes,
/// and never a name Windows reserves for a device (`con`, `con.txt`, any
/// case).
///
/// It is usually the application's identifier (`com.example.notes`), which
/// keeps two applications' values apart on a desktop where every application
/// shares one data root.
///
/// ```
/// use flui_platform::AppDataDir;
///
/// assert!(AppDataDir::try_new("com.example.notes").is_ok());
/// assert!(AppDataDir::try_new("../notes").is_err());
/// assert!(AppDataDir::try_new("Con.example").is_err());
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct AppDataDir(String);

/// Why a name is not a valid [`AppDataDir`].
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("`{name}` is not an application data directory: {reason}")]
pub struct InvalidAppDataDir {
    name: String,
    reason: &'static str,
}

impl InvalidAppDataDir {
    /// The refused name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }
}

/// The longest application data directory name, in bytes: the longest file
/// name the desktop file systems accept.
const MAX_DIR_LEN: usize = 255;

impl AppDataDir {
    /// Check `name` against the rules on [`AppDataDir`].
    ///
    /// # Errors
    ///
    /// [`InvalidAppDataDir`] naming the first rule `name` breaks.
    pub fn try_new(name: impl Into<String>) -> Result<Self, InvalidAppDataDir> {
        let name = name.into();
        match validate_dir(name.as_bytes()) {
            Ok(()) => Ok(Self(name)),
            Err(reason) => Err(InvalidAppDataDir { name, reason }),
        }
    }

    /// The directory name's text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for AppDataDir {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Why `name` is not a valid [`AppDataDir`], if it is not.
fn validate_dir(name: &[u8]) -> Result<(), &'static str> {
    let Some((&first, _)) = name.split_first() else {
        return Err("it is empty");
    };
    if name.len() > MAX_DIR_LEN {
        return Err("it is longer than 255 bytes");
    }
    if !first.is_ascii_alphanumeric() {
        return Err("it must start with an ASCII letter or a digit");
    }
    if !name
        .iter()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        return Err("it may hold only ASCII letters, digits, `.`, `_` and `-`");
    }
    if name.ends_with(b".") {
        return Err("it must not end with `.`, which Windows drops");
    }
    let stem = name.split(|byte| *byte == b'.').next().unwrap_or(name);
    if is_reserved_device(&stem.to_ascii_lowercase()) {
        return Err("it must not be a name Windows reserves for a device");
    }
    Ok(())
}

/// Which stored value an edit was based on.
///
/// Equal bytes have equal versions. A version is compared only within the
/// running process: it is not a format and is never written anywhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StoredVersion(Option<(u64, u64)>);

impl StoredVersion {
    /// The version of a name that holds no value.
    pub const ABSENT: Self = Self(None);

    /// The version of a value holding `bytes`. A [`Storage`] reports this
    /// for what it read or wrote. A value read a piece at a time gets the
    /// same one from [`StoredVersionBuilder`].
    #[must_use]
    pub fn of_bytes(bytes: &[u8]) -> Self {
        let mut version = StoredVersionBuilder::default();
        version.push(bytes);
        version.finish()
    }

    /// The length in bytes of the value this version names; `None` for
    /// [`ABSENT`](Self::ABSENT). A [`Storage`] compares it with a stored
    /// value's length before reading the value to compare versions, so a
    /// value of a different length is never read for the comparison.
    ///
    /// ```
    /// use flui_platform::StoredVersion;
    ///
    /// assert_eq!(StoredVersion::of_bytes(b"notes").byte_len(), Some(5));
    /// assert_eq!(StoredVersion::ABSENT.byte_len(), None);
    /// ```
    #[must_use]
    pub fn byte_len(&self) -> Option<u64> {
        self.0.map(|(len, _)| len)
    }
}

/// The version of a value a [`Storage`] reads a piece at a time, so one of
/// any length is versioned without being held whole: the pieces in order,
/// however they are cut, give the version of all their bytes.
///
/// ```
/// use flui_platform::{StoredVersion, StoredVersionBuilder};
///
/// let mut version = StoredVersionBuilder::default();
/// version.push(b"no");
/// version.push(b"tes");
/// assert_eq!(version.finish(), StoredVersion::of_bytes(b"notes"));
/// ```
#[derive(Clone, Debug, Default)]
pub struct StoredVersionBuilder {
    len: u64,
    /// Hashes the bytes as one stream wherever they are cut. `Hasher` leaves that to each hasher;
    /// std's does so, as `a_value_read_in_pieces_has_the_version_of_its_bytes` holds.
    hasher: DefaultHasher,
}

impl StoredVersionBuilder {
    /// Take the next `piece` of the value.
    pub fn push(&mut self, piece: &[u8]) {
        self.len += u64::try_from(piece.len()).expect("BUG: a byte length fits in u64");
        self.hasher.write(piece);
    }

    /// The version of every byte taken.
    #[must_use]
    pub fn finish(self) -> StoredVersion {
        StoredVersion(Some((self.len, self.hasher.finish())))
    }
}

/// What [`Storage::read`] found under a name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredValue {
    /// The value, or `None` when the name holds none.
    pub bytes: Option<Vec<u8>>,
    /// The version of [`Self::bytes`]: [`StoredVersion::ABSENT`] for none.
    pub version: StoredVersion,
}

/// Where [`Storage::copy_aside`] kept a value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CopiedAside {
    /// The name the copy is stored under, `<name>.corrupt-<n>`, in the
    /// scope of the name it was copied from.
    pub kept_as: String,
    /// The version of the bytes copied, which the original name still holds
    /// unless a write replaced them since.
    pub version: StoredVersion,
}

/// How [`Storage::publish`] treats the value already stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum WriteMode {
    /// Replace whatever is stored: the last writer wins.
    Replace,
    /// Write only while the stored value is still this version; otherwise
    /// refuse with [`StorageError::Conflict`].
    IfUnchanged(StoredVersion),
}

/// Why a [`Storage`] request failed.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum StorageError {
    /// What the request needs is not here: the platform keeps no files, no
    /// storage was configured, or the storage directory cannot be locked, so
    /// a write based on a version cannot be made safely there.
    #[error("storage cannot do this: {0}")]
    Unsupported(#[from] Unsupported),
    /// The request needs a stored value and the name holds none.
    #[error("no value is stored under this name")]
    NotFound,
    /// The value or its directory cannot be reached: no permission, a
    /// directory in the file's place, a removed medium.
    #[error("the stored value is inaccessible: {kind}")]
    Inaccessible {
        /// What the operating system reported.
        kind: std::io::ErrorKind,
    },
    /// Another process holds the value; trying again later may succeed.
    #[error("the stored value is in use by another process")]
    Busy,
    /// The disk is full.
    #[error("the disk is full")]
    Full,
    /// The value is longer than the caller's limit; it was not read whole.
    #[error("the stored value is {len} bytes, over the {limit}-byte limit")]
    TooLarge {
        /// The value's length in bytes.
        len: u64,
        /// The limit the caller set.
        limit: u64,
    },
    /// The stored value changed since the version the write was based on.
    #[error("the stored value changed since it was read")]
    Conflict,
    /// A newer value of the same name replaced this one before it was
    /// written.
    #[error("a newer value replaced this one before it was written")]
    Superseded,
    /// The request was dropped before it completed.
    #[error("the storage request was cancelled")]
    Cancelled,
}

impl StorageError {
    /// What is not here, when that is why the request failed.
    #[must_use]
    pub const fn unsupported(&self) -> Option<Unsupported> {
        match self {
            Self::Unsupported(unsupported) => Some(*unsupported),
            Self::NotFound
            | Self::Inaccessible { .. }
            | Self::Busy
            | Self::Full
            | Self::TooLarge { .. }
            | Self::Conflict
            | Self::Superseded
            | Self::Cancelled => None,
        }
    }
}
