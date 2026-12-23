//! [`FileStore`]: one file per name, replaced atomically.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, ErrorKind, Read, Write};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use flui_foundation::durable::{sync_file, sync_folder};
use flui_foundation::sync::CrossThreadMutex;
use flui_platform::{
    CopiedAside, StorageError, StorageName, Stored, StoredVersion, StoredVersionBuilder,
    Unsupported, UnsupportedReason, WriteMode,
};

use super::DataDirs;
use super::os_error::{lock_error, replace_error, storage_error};

/// The file in each root that a write based on a version locks while it
/// compares and replaces. Every process sharing the root locks the same file.
const LOCK_FILE: &str = ".flui-storage.lock";

/// The directory under the local root that machine-local values live in, so
/// they stay apart from roaming values even when both roots name the same
/// directory (Linux), however the two paths are spelled. A [`StorageName`]
/// cannot start with `.`, so no value is ever named like it.
const MACHINE_LOCAL_DIR: &str = ".machine-local";

/// The start of every file this store stages a write in. Specific to this
/// store, so a sweep never touches another program's temporary files.
const STAGED_PREFIX: &str = ".flui-staged-";

/// What joins a value's name and a copy's number in the name
/// [`FileStore::copy_aside`] keeps the copy under. A [`StorageName`] cannot
/// hold `.`, so no value is ever named like a copy.
const COPY_INFIX: &str = ".corrupt-";

/// How old a staged file no writer holds locked must be before a sweep removes
/// it as the leftover of a killed one. A live writer lets go of its lock only
/// for the moment before it takes it and the one before the rename; where the
/// file system has no locks, the age alone tells a leftover.
const STALE_STAGED_AGE: Duration = Duration::from_secs(60);

/// How much of a value is in memory at once while it is compared or copied.
const PIECE: usize = 64 * 1024;

/// One of the store's two directories.
#[derive(Debug)]
struct Root {
    dir: PathBuf,
    /// When a write of this store next sweeps `dir` of killed writers' files;
    /// `None` once a sweep left none. Calls come from any thread.
    sweep_from: CrossThreadMutex<Option<Instant>>,
}

impl Root {
    fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            sweep_from: CrossThreadMutex::new(Some(Instant::now())),
        }
    }

    /// Before a write into `dir`, whatever its mode, remove what killed writers
    /// left there. The store's first write does, and one more each
    /// [`STALE_STAGED_AGE`] while a staged file is still there that may be a
    /// leftover: any other write costs no listing of the directory. A writer
    /// killed later is swept up after by the next process.
    fn sweep_if_due(&self) {
        let now = Instant::now();
        let due = self.sweep_from.lock().take_if(|from| *from <= now);
        if due.is_some() && !sweep_staged_files(&self.dir) {
            *self.sweep_from.lock() = Some(now + STALE_STAGED_AGE);
        }
    }
}

/// A store of named byte values, one file each, under the two roots of a
/// [`DataDirs`].
///
/// Each call blocks on the disk until it is done: run it off the owner
/// thread. `flui-app`'s storage host runs it on the IO runtime's blocking
/// threads on FLUI's default pools, off the IO workers, and in the IO task
/// on a host's own IO pool (an embedder's).
/// Calls on the same root from several threads or processes are safe: a
/// value is replaced by one rename of a fully written file, and a write
/// based on a version holds the root's lock while it compares and replaces;
/// [`WriteMode::Replace`] takes no lock, and the last writer wins.
pub struct FileStore {
    roaming: Root,
    local: Root,
    /// Called at each step of a write; a test interrupts or pauses the write
    /// there.
    #[cfg(test)]
    step_hook: Option<StepHook>,
}

impl FileStore {
    /// A store under `dirs`. Nothing is created until the first write.
    ///
    /// Roaming values live directly under `dirs.roaming`; machine-local ones
    /// under `dirs.local/.machine-local`, so equal text in the two scopes
    /// names two files even when both roots are one directory.
    #[must_use]
    pub fn new(dirs: DataDirs) -> Self {
        let DataDirs { roaming, local } = dirs;
        Self {
            roaming: Root::new(roaming),
            local: Root::new(local.join(MACHINE_LOCAL_DIR)),
            #[cfg(test)]
            step_hook: None,
        }
    }

    /// Read the value stored under `name`.
    ///
    /// A missing value, or a missing root, is `Ok` with no bytes and
    /// [`StoredVersion::ABSENT`].
    ///
    /// # Errors
    ///
    /// [`StorageError::TooLarge`] for a value over `limit` bytes, found from
    /// its length before it is read. When the file grew past the limit while
    /// it was being read, at most `limit + 1` bytes are read and
    /// [`TooLarge::len`](StorageError::TooLarge) is a lower bound of its
    /// length. [`StorageError::Busy`] while another
    /// process holds the file; [`StorageError::Inaccessible`] when it cannot
    /// be read (no permission, a directory in its place).
    pub fn read(&self, name: &StorageName, limit: u64) -> Result<Stored, StorageError> {
        let target = self.root_of(name).dir.join(name.as_str());
        let Some((value, len)) = open_value(&target)? else {
            return Ok(Stored {
                bytes: None,
                version: StoredVersion::ABSENT,
            });
        };
        if len > limit {
            return Err(StorageError::TooLarge { len, limit });
        }
        // The file may have grown since its length was read: read one byte
        // past the limit at most, never the whole file.
        let mut bytes = Vec::with_capacity(usize::try_from(len).unwrap_or(0));
        value
            .take(limit.saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(|error| storage_error(&error))?;
        let len = u64::try_from(bytes.len()).expect("BUG: a byte length fits in u64");
        if len > limit {
            return Err(StorageError::TooLarge { len, limit });
        }
        Ok(Stored {
            version: StoredVersion::of_bytes(&bytes),
            bytes: Some(bytes),
        })
    }

    /// Store `bytes` under `name`, creating the root on the first write.
    ///
    /// The bytes go to a uniquely named file in the root, are flushed to the
    /// disk, and replace the value with one rename, so the old value stays
    /// whole until the new one is complete. Under
    /// [`WriteMode::IfUnchanged`] the root's lock is held from comparing the
    /// stored version to replacing it.
    ///
    /// Returns the version of the value now stored. A write that fails
    /// leaves the old value and no staged file behind.
    ///
    /// # Errors
    ///
    /// [`StorageError::Conflict`] when the stored version is not the base;
    /// [`StorageError::Busy`] while another writer holds the lock or another
    /// process holds the file without letting it be replaced (trying again
    /// later may succeed); [`StorageError::Unsupported`] (`NotOnThisDevice`)
    /// for a based write on a file system without locks;
    /// [`StorageError::Full`];
    /// [`StorageError::Inaccessible`] for a target or root that refuses the
    /// write for good (no permission, a read-only file, a directory in its
    /// place), never retried.
    pub fn write(
        &self,
        name: &StorageName,
        bytes: &[u8],
        mode: WriteMode,
    ) -> Result<StoredVersion, StorageError> {
        let root = self.root_of(name);
        create_owner_only_dirs(&root.dir).map_err(|error| storage_error(&error))?;
        root.sweep_if_due();
        let root = &root.dir;
        let target = root.join(name.as_str());

        // Held until this function returns: past the rename.
        let _lock = match mode {
            WriteMode::Replace => None,
            WriteMode::IfUnchanged(base) => {
                let lock = lock_root(root)?;
                if !holds_version(&target, base)? {
                    return Err(StorageError::Conflict);
                }
                Some(lock)
            }
            // A mode this store does not know how to honour is refused
            // rather than guessed at.
            _ => return Err(Unsupported::new(UnsupportedReason::NotOnThisPlatform).into()),
        };
        if self.reach(Step::VersionChecked).is_break() {
            return Err(StorageError::Cancelled);
        }

        let staged = stage(root).map_err(|error| storage_error(&error))?;
        if self.reach(Step::Staged).is_break() {
            return Err(interrupted(staged.into_temp_path()));
        }
        let (head, tail) = bytes.split_at(bytes.len() / 2);
        staged
            .as_file()
            .write_all(head)
            .map_err(|error| storage_error(&error))?;
        if self.reach(Step::HalfWritten).is_break() {
            return Err(interrupted(staged.into_temp_path()));
        }
        staged
            .as_file()
            .write_all(tail)
            .and_then(|()| sync_file(staged.as_file()))
            .map_err(|error| storage_error(&error))?;
        if self.reach(Step::Flushed).is_break() {
            return Err(interrupted(staged.into_temp_path()));
        }

        // Closed before the rename; deleted on drop unless the rename took it.
        let mut staged = staged.into_temp_path();
        // `std::fs::rename`, not `NamedTempFile::persist`: on Windows `std`
        // passes a `\\?\` path, so a target past 260 characters works, and
        // falls back to POSIX-semantics replacement when the plain move is
        // refused.
        fs::rename(&staged, &target).map_err(|error| replace_error(&error, &target))?;
        staged.disable_cleanup(true);
        sync_folder(root);
        if self.reach(Step::Replaced).is_break() {
            return Err(StorageError::Cancelled);
        }
        Ok(StoredVersion::of_bytes(bytes))
    }

    /// Copy the value stored under `name` to the first free file
    /// `<name>.corrupt-<n>` beside it, counting `n` from 1, and leave `name`
    /// as it is.
    ///
    /// The copy is staged as a write's bytes are, and takes a name it claimed
    /// with an exclusive create: two copies, from this process or another, never
    /// share one, and a copy cut short never has one. It is flushed to the disk
    /// before this returns. The value is read once, a piece at a time, so one of
    /// any length takes little memory and the returned version is the version of
    /// exactly the bytes copied.
    ///
    /// # Errors
    ///
    /// [`StorageError::NotFound`] when `name` holds no value;
    /// [`StorageError::Busy`], [`StorageError::Full`] and
    /// [`StorageError::Inaccessible`] as for [`read`](Self::read) and
    /// [`write`](Self::write). A copy that fails leaves no file behind.
    pub fn copy_aside(&self, name: &StorageName) -> Result<CopiedAside, StorageError> {
        let root = &self.root_of(name).dir;
        let (value, len) = open_value(&root.join(name.as_str()))?.ok_or(StorageError::NotFound)?;
        let staged = stage(root).map_err(|error| storage_error(&error))?;
        // A value that grows meanwhile is copied to the length it had: the
        // copy's version is then no longer the stored one, and a write based
        // on it is refused.
        let version = read_pieces(value.take(len), |piece| staged.as_file().write_all(piece))
            .and_then(|version| sync_file(staged.as_file()).map(|()| version))
            .map_err(|error| storage_error(&error))?;
        if self.reach(Step::Flushed).is_break() {
            return Err(interrupted(staged.into_temp_path()));
        }
        let mut staged = staged.into_temp_path();
        let kept_as = claim_copy(root, name)?;
        let kept = root.join(&kept_as);
        if let Err(error) = fs::rename(&staged, &kept) {
            if let Err(removal) = fs::remove_file(&kept) {
                tracing::debug!(%removal, kept_as, "removing a failed copy failed");
            }
            return Err(replace_error(&error, &kept));
        }
        staged.disable_cleanup(true);
        sync_folder(root);
        Ok(CopiedAside { kept_as, version })
    }

    /// The root `name` lives under.
    fn root_of(&self, name: &StorageName) -> &Root {
        if name.is_machine_local() {
            &self.local
        } else {
            &self.roaming
        }
    }

    #[cfg(not(test))]
    #[expect(
        clippy::unused_self,
        reason = "the test build reads the step hook from `self`"
    )]
    fn reach(&self, _step: Step) -> ControlFlow<()> {
        ControlFlow::Continue(())
    }
}

/// A point a write passes; a test stops the write there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    /// The root is locked (for a based write) and the version compared.
    VersionChecked,
    /// The staged file exists, empty.
    Staged,
    /// Half the bytes are in the staged file.
    HalfWritten,
    /// Every byte is in the staged file and flushed to the disk.
    Flushed,
    /// The staged file replaced the target.
    Replaced,
}

/// Lock `root` for a based write.
fn lock_root(root: &Path) -> Result<File, StorageError> {
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join(LOCK_FILE))
        .map_err(|error| storage_error(&error))?;
    match lock.try_lock() {
        Ok(()) => Ok(lock),
        Err(TryLockError::WouldBlock) => Err(StorageError::Busy),
        Err(TryLockError::Error(error)) => Err(lock_error(&error)),
    }
}

/// Create a uniquely named file in `root` to stage a write in, removed when it
/// is dropped, and locked where the file system can: whatever its age, a sweep
/// leaves a file its writer still holds.
fn stage(root: &Path) -> io::Result<tempfile::NamedTempFile> {
    let staged = tempfile::Builder::new()
        .prefix(STAGED_PREFIX)
        // `std` opens the file: it takes paths past 260 characters on
        // Windows, and marks nothing temporary on the file that becomes
        // the value.
        .make_in(root, create_owner_only)?;
    if let Err(error) = staged.as_file().try_lock() {
        tracing::debug!(%error, "a staged file is not locked: its age alone keeps it from a sweep");
    }
    Ok(staged)
}

/// Claim the first free `<name>.corrupt-<n>` in `root` with an empty file made
/// exclusively; its file name.
fn claim_copy(root: &Path, name: &StorageName) -> Result<String, StorageError> {
    for n in 1_u64.. {
        let kept_as = format!("{}{COPY_INFIX}{n}", name.as_str());
        match create_owner_only(&root.join(&kept_as)) {
            Ok(_claimed) => return Ok(kept_as),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(storage_error(&error)),
        }
    }
    unreachable!("BUG: a root holds fewer than 2^64 copies of one value")
}

/// Open the value at `target`; the file and its length, or `None` where
/// nothing is stored. A pipe or a device in the value's place is refused
/// without waiting for whoever would fill it, and so is a directory.
fn open_value(target: &Path) -> Result<Option<(File, u64)>, StorageError> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = match options.open(target) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        // On Windows, opening a directory without `FILE_FLAG_BACKUP_SEMANTICS`
        // fails with `PermissionDenied`; distinguish a directory in place of
        // the file from an actual permission failure.
        Err(error)
            if error.kind() == ErrorKind::PermissionDenied
                && fs::metadata(target).is_ok_and(|m| m.is_dir()) =>
        {
            return Err(StorageError::Inaccessible {
                kind: ErrorKind::IsADirectory,
            });
        }
        Err(error) => return Err(storage_error(&error)),
    };
    let metadata = file.metadata().map_err(|error| storage_error(&error))?;
    if metadata.is_dir() {
        return Err(StorageError::Inaccessible {
            kind: ErrorKind::IsADirectory,
        });
    }
    if !metadata.is_file() {
        return Err(StorageError::Inaccessible {
            kind: ErrorKind::InvalidInput,
        });
    }
    Ok(Some((file, metadata.len())))
}

/// Read `value` to its end a piece at a time, so one of any length takes no
/// more memory than [`PIECE`], and hand each piece to `take`; the version of
/// the bytes read.
fn read_pieces(
    mut value: impl Read,
    mut take: impl FnMut(&[u8]) -> io::Result<()>,
) -> io::Result<StoredVersion> {
    let mut version = StoredVersionBuilder::default();
    let mut piece = vec![0; PIECE];
    loop {
        match value.read(&mut piece) {
            Ok(0) => return Ok(version.finish()),
            Ok(len) => {
                version.push(&piece[..len]);
                take(&piece[..len])?;
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}

/// Whether `target` holds the value `base` names. The lengths are compared
/// first, so a value of another length, however long, is never read; one of
/// the same length is read and hashed, never past that length.
fn holds_version(target: &Path, base: StoredVersion) -> Result<bool, StorageError> {
    let Some((value, len)) = open_value(target)? else {
        return Ok(base == StoredVersion::ABSENT);
    };
    if base.byte_len() != Some(len) {
        return Ok(false);
    }
    let stored = read_pieces(value.take(len.saturating_add(1)), |_| Ok(()))
        .map_err(|error| storage_error(&error))?;
    Ok(stored == base)
}

/// Remove files staged in `root` whose writer was killed before its rename.
/// Returns whether none is left: a live writer's, one too young to tell, and
/// one that cannot be inspected or removed are for a later sweep.
fn sweep_staged_files(root: &Path) -> bool {
    let Ok(entries) = fs::read_dir(root) else {
        return false;
    };
    let mut none_left = true;
    for entry in entries.filter_map(Result::ok) {
        if !entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(STAGED_PREFIX))
        {
            continue;
        }
        if let Err(error) = remove_leftover(&entry.path()) {
            none_left = false;
            tracing::debug!(%error, path = %entry.path().display(), "a staged file is left for a later sweep");
        }
    }
    none_left
}

/// Remove the staged file at `path` unless its writer may still rename it.
fn remove_leftover(path: &Path) -> io::Result<()> {
    let file = File::options().read(true).write(true).open(path)?;
    // Held until the file is gone. An error other than a holder's lock is a
    // file system without locks, where the age decides.
    if let Err(TryLockError::WouldBlock) = file.try_lock() {
        return Err(ErrorKind::ResourceBusy.into());
    }
    let age = file.metadata()?.modified()?.elapsed();
    // A time in the future is no age.
    if age.is_ok_and(|age| age > STALE_STAGED_AGE) {
        fs::remove_file(path)
    } else {
        Err(ErrorKind::ResourceBusy.into())
    }
}

/// Create `path`, which must not exist, for writing; on Unix readable and
/// writable by its owner only, whatever the umask, as a value or a copy of
/// one is the user's data.
fn create_owner_only(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

/// Create `root` and every missing directory above it; on Unix each one it
/// creates is reachable by its owner only, whatever the umask, and its name is
/// synced: a value that outlasts a power loss is reached through it.
/// Directories that exist keep their permissions.
fn create_owner_only_dirs(root: &Path) -> io::Result<()> {
    let missing = root.ancestors().take_while(|folder| !folder.exists());
    let missing: Vec<&Path> = missing.collect();
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(root)?;
    for above in missing.into_iter().filter_map(Path::parent) {
        sync_folder(above);
    }
    Ok(())
}

/// Leave the staged file where a killed process would leave it.
fn interrupted(mut staged: tempfile::TempPath) -> StorageError {
    staged.disable_cleanup(true);
    StorageError::Cancelled
}

/// What a test runs at each [`Step`] of a write.
#[cfg(test)]
type StepHook = std::sync::Arc<dyn Fn(Step) -> ControlFlow<()> + Send + Sync>;

#[cfg(test)]
impl FileStore {
    fn with_step_hook(
        mut self,
        hook: impl Fn(Step) -> ControlFlow<()> + Send + Sync + 'static,
    ) -> Self {
        self.step_hook = Some(std::sync::Arc::new(hook));
        self
    }

    fn reach(&self, step: Step) -> ControlFlow<()> {
        self.step_hook
            .as_ref()
            .map_or(ControlFlow::Continue(()), |hook| hook(step))
    }
}

impl std::fmt::Debug for FileStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileStore")
            .field("roaming", &self.roaming)
            .field("local", &self.local)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use std::ops::ControlFlow;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use flui_platform::{StorageError, StorageName, StoredVersion, WriteMode};

    use super::{FileStore, STAGED_PREFIX, STALE_STAGED_AGE, Step};
    use crate::storage::DataDirs;
    use crate::table_test::run_table;

    const NOTES: StorageName = StorageName::from_static("notes");
    const OLD: &[u8] = b"flui-document notes 1 1\n{\"titles\":[\"old\"]}";
    const NEW: &[u8] = b"flui-document notes 1 2\n{\"titles\":[\"new\",\"longer\"]}";

    /// The files in `dir` this store staged a write in.
    fn staged_files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        std::fs::read_dir(dir)
            .expect("the root exists")
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name.starts_with(STAGED_PREFIX))
            })
            .map(|entry| entry.path())
            .collect()
    }

    /// Make `path` look written longer ago than a leftover has to be.
    fn age(path: &std::path::Path) {
        let old = std::time::SystemTime::now() - STALE_STAGED_AGE - Duration::from_secs(5);
        std::fs::File::options()
            .write(true)
            .open(path)
            .and_then(|file| file.set_modified(old))
            .expect("age the file");
    }

    /// A writer killed before its rename leaves its staged file. A store's
    /// first write into a root, in either mode, removes one of a minute and
    /// more, and leaves a younger one and another program's file alone; the
    /// store sweeps again a minute later, and lists nothing in between nor once
    /// a sweep left none.
    #[test]
    fn a_store_sweeps_stale_staged_files_until_none_is_left() {
        for mode in [
            WriteMode::Replace,
            WriteMode::IfUnchanged(StoredVersion::ABSENT),
        ] {
            let dir = tempfile::tempdir().expect("temp dir");
            let root = dirs_in(&dir).roaming;
            for _ in 0..2 {
                assert_eq!(
                    interrupted_at(&dir, Step::Flushed).write(&NOTES, NEW, WriteMode::Replace),
                    Err(StorageError::Cancelled)
                );
            }
            let orphans = staged_files(&root);
            assert_eq!(orphans.len(), 2, "both killed writers left a file");
            age(&orphans[0]);
            let foreign = root.join(".tmp-another-program");
            std::fs::write(&foreign, b"theirs").expect("another program's file");
            age(&foreign);

            let store = FileStore::new(dirs_in(&dir));
            store.write(&NOTES, OLD, mode).expect("the write lands");

            assert_eq!(staged_files(&root), vec![orphans[1].clone()], "{mode:?}");
            assert!(foreign.exists(), "another program's file is not swept");

            let write = |what: &str| {
                store
                    .write(&NOTES, NEW, WriteMode::Replace)
                    .unwrap_or_else(|error| panic!("the write {what} lands: {error}"));
                staged_files(&root).len()
            };
            age(&orphans[1]);
            assert_eq!(write("right after"), 1, "a sweep a minute at most");
            let next = store.roaming.sweep_from.lock().replace(Instant::now());
            assert!(next.is_some_and(|next| next > Instant::now()));
            assert_eq!(write("a minute later"), 0, "swept once it is old enough");
            assert_eq!(*store.roaming.sweep_from.lock(), None, "none was left");
            assert!(foreign.exists(), "another program's file is not swept");
        }
    }

    /// A write whose disk is slow keeps its staged file for longer than a
    /// leftover has to be old. The store of another process leaves it alone,
    /// since its writer holds it locked, and the write lands.
    #[test]
    fn a_sweep_leaves_a_live_writers_staged_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (dirs, root) = (dirs_in(&dir), dirs_in(&dir).roaming);
        let slow = FileStore::new(dirs_in(&dir)).with_step_hook(move |step| {
            if step == Step::Flushed {
                let staged = staged_files(&root);
                age(&staged[0]);
                FileStore::new(dirs.clone())
                    .write(&NOTES, OLD, WriteMode::Replace)
                    .expect("another process writes meanwhile");
                assert_eq!(staged_files(&root), staged, "the live writer's file");
            }
            ControlFlow::Continue(())
        });
        slow.write(&NOTES, NEW, WriteMode::Replace)
            .expect("the slow write lands");
        let stored = slow.read(&NOTES, 1024).expect("the value reads");
        assert_eq!(stored.bytes.as_deref(), Some(NEW));
    }

    /// A process killed while it copies a value aside leaves no copy: a cut
    /// one under a copy's name would be taken for the whole value.
    #[test]
    fn a_copy_cut_short_has_no_name() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = FileStore::new(dirs_in(&dir));
        store
            .write(&NOTES, OLD, WriteMode::Replace)
            .expect("the value is stored");
        assert_eq!(
            interrupted_at(&dir, Step::Flushed).copy_aside(&NOTES),
            Err(StorageError::Cancelled)
        );
        let root = dirs_in(&dir).roaming;
        assert!(!root.join("notes.corrupt-1").exists());
        let copied = store.copy_aside(&NOTES).expect("the next copy lands");
        assert_eq!(copied.kept_as, "notes.corrupt-1");
        let copy = std::fs::read(root.join(copied.kept_as)).expect("the copy reads");
        assert_eq!(copy, OLD);
    }

    fn dirs_in(dir: &tempfile::TempDir) -> DataDirs {
        DataDirs {
            roaming: dir.path().join("roaming"),
            local: dir.path().join("local"),
        }
    }

    /// A store whose writes stop at `step` the way a killed process would.
    fn interrupted_at(dir: &tempfile::TempDir, step: Step) -> FileStore {
        FileStore::new(dirs_in(dir)).with_step_hook(move |reached| {
            if reached == step {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        })
    }

    /// Write `OLD` (or nothing), interrupt a based write of `NEW` at `step`,
    /// check that a fresh store reads `expected`, then that a based write
    /// from that state still succeeds.
    fn interrupt(step: Step, with_old: bool, expected: Option<&[u8]>) {
        let dir = tempfile::tempdir().expect("temp dir");
        let base = if with_old {
            FileStore::new(dirs_in(&dir))
                .write(&NOTES, OLD, WriteMode::Replace)
                .expect("the old value is written")
        } else {
            StoredVersion::ABSENT
        };
        assert_eq!(
            interrupted_at(&dir, step).write(&NOTES, NEW, WriteMode::IfUnchanged(base)),
            Err(StorageError::Cancelled),
            "the write stops at {step:?}"
        );

        let next_run = FileStore::new(dirs_in(&dir));
        let stored = next_run.read(&NOTES, 1024).expect("the value reads");
        assert_eq!(
            stored.bytes.as_deref(),
            expected,
            "after stopping at {step:?}"
        );
        next_run
            .write(&NOTES, b"after", WriteMode::IfUnchanged(stored.version))
            .expect("a based write after the interruption succeeds");
    }

    fn interrupted_after_the_lock_keeps_the_old_value() {
        interrupt(Step::VersionChecked, true, Some(OLD));
    }

    fn interrupted_with_an_empty_staged_file_keeps_the_old_value() {
        interrupt(Step::Staged, true, Some(OLD));
    }

    fn interrupted_half_written_keeps_the_old_value() {
        interrupt(Step::HalfWritten, true, Some(OLD));
    }

    fn interrupted_after_the_flush_keeps_the_old_value() {
        interrupt(Step::Flushed, true, Some(OLD));
    }

    fn interrupted_after_the_replace_reads_the_new_value() {
        interrupt(Step::Replaced, true, Some(NEW));
    }

    fn interrupted_first_write_reads_as_absent() {
        interrupt(Step::HalfWritten, false, None);
    }

    /// A process killed at any step of a write leaves the old whole value
    /// or the new whole value, never a mix, and the next write proceeds.
    ///
    /// Limit: `sync_all` matters only on power loss, which no test here can
    /// cause; a killed process loses nothing the kernel already holds.
    #[test]
    fn file_store_interruption_matrix() {
        run_table(
            "file_store_interruption_matrix",
            &[
                (
                    "interrupted_after_the_lock_keeps_the_old_value",
                    interrupted_after_the_lock_keeps_the_old_value,
                ),
                (
                    "interrupted_with_an_empty_staged_file_keeps_the_old_value",
                    interrupted_with_an_empty_staged_file_keeps_the_old_value,
                ),
                (
                    "interrupted_half_written_keeps_the_old_value",
                    interrupted_half_written_keeps_the_old_value,
                ),
                (
                    "interrupted_after_the_flush_keeps_the_old_value",
                    interrupted_after_the_flush_keeps_the_old_value,
                ),
                (
                    "interrupted_after_the_replace_reads_the_new_value",
                    interrupted_after_the_replace_reads_the_new_value,
                ),
                (
                    "interrupted_first_write_reads_as_absent",
                    interrupted_first_write_reads_as_absent,
                ),
            ],
        );
    }

    /// Two stores on one directory, in two threads, both write from the
    /// same base. The first is held between comparing the version and
    /// replacing the file until the second has tried once; exactly one write
    /// lands and the other is refused, and the file holds the winner's
    /// bytes.
    #[test]
    fn two_threads_interleave_and_exactly_one_conflicts() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (checked_tx, checked_rx) = mpsc::channel::<()>();
        let (tried_tx, tried_rx) = mpsc::channel::<()>();
        let tried_rx = flui_foundation::sync::CrossThreadMutex::new(tried_rx);

        let first = FileStore::new(dirs_in(&dir)).with_step_hook(move |step| {
            if step == Step::VersionChecked {
                checked_tx.send(()).expect("the second writer waits");
                // Bounded, so a store that lets the second write through
                // without waiting still finishes and fails the assertions.
                let _ = tried_rx.lock().recv_timeout(Duration::from_secs(10));
            }
            ControlFlow::Continue(())
        });
        let second = FileStore::new(dirs_in(&dir));

        let (first_result, second_result) = std::thread::scope(|scope| {
            let first = scope.spawn(|| {
                first.write(
                    &NOTES,
                    b"first",
                    WriteMode::IfUnchanged(StoredVersion::ABSENT),
                )
            });
            let second = scope.spawn(move || {
                checked_rx
                    .recv_timeout(Duration::from_secs(10))
                    .expect("the first writer compared its version");
                let mut result = second.write(
                    &NOTES,
                    b"second",
                    WriteMode::IfUnchanged(StoredVersion::ABSENT),
                );
                tried_tx.send(()).expect("the first writer is waiting");
                while result == Err(StorageError::Busy) {
                    std::thread::sleep(Duration::from_millis(1));
                    result = second.write(
                        &NOTES,
                        b"second",
                        WriteMode::IfUnchanged(StoredVersion::ABSENT),
                    );
                }
                result
            });
            (
                first.join().expect("first writer"),
                second.join().expect("second writer"),
            )
        });

        let results = [&first_result, &second_result];
        let conflicts = results
            .iter()
            .filter(|result| ***result == Err(StorageError::Conflict))
            .count();
        assert_eq!(
            conflicts, 1,
            "exactly one write is refused: {first_result:?}, {second_result:?}"
        );
        let winner: &[u8] = if first_result.is_ok() {
            b"first"
        } else {
            b"second"
        };
        let stored = FileStore::new(dirs_in(&dir))
            .read(&NOTES, 1024)
            .expect("the value reads");
        assert_eq!(stored.bytes.as_deref(), Some(winner));
    }
}
