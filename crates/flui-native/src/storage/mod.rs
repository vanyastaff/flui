//! The file store behind application persistence.
//!
//! [`FileStore`] keeps one file per [`StorageName`] under two roots
//! ([`DataDirs`]): values made with [`StorageName::from_static`] under the
//! roaming root, values made with [`StorageName::machine_local`] under the
//! local one. Its calls block on the disk, so the host runs them on an IO
//! thread and hands their results to a frame; nothing here is polled inside
//! one.
//!
//! Every write is staged in a uniquely named file next to its target and
//! moved over it with one rename, so a reader, or the next run after a crash,
//! sees the old value or the new one and never a mix. A write based on a
//! version ([`WriteMode::IfUnchanged`]) holds a short lock on the root while
//! it compares and replaces, so two processes sharing the directory cannot
//! both succeed from the same base.
//!
//! wasm32 has no file system: there [`FileStore`] keeps one record per name
//! in the page's IndexedDB, under the roots as key prefixes, and its calls
//! return futures the host's IO task awaits. A based write compares and
//! replaces inside one readwrite transaction, which the browser does not
//! interleave with another tab's.
//!
//! [`StorageName`]: flui_platform::StorageName
//! [`StorageName::from_static`]: flui_platform::StorageName::from_static
//! [`StorageName::machine_local`]: flui_platform::StorageName::machine_local
//! [`WriteMode::IfUnchanged`]: flui_platform::WriteMode::IfUnchanged

use std::path::PathBuf;

use flui_platform::AppDataDir;

#[cfg(not(target_arch = "wasm32"))]
mod cache_folder;
#[cfg(not(target_arch = "wasm32"))]
mod container;
#[cfg(not(target_arch = "wasm32"))]
mod file_store;
#[cfg(not(target_arch = "wasm32"))]
mod os_error;
#[cfg(target_arch = "wasm32")]
mod page_store;
#[cfg(not(target_arch = "wasm32"))]
mod process_store;

mod headless;
mod memory_store;
// Every host but Android and headless keeps its data there.
#[cfg(any(windows, apple_host, target_arch = "wasm32", linux_host))]
mod user_dirs;

#[cfg(not(target_arch = "wasm32"))]
pub use cache_folder::CacheFolder;
#[cfg(not(target_arch = "wasm32"))]
pub use file_store::FileStore;
pub(crate) use headless::HeadlessData;
pub(crate) use memory_store::MemoryStore;
#[cfg(target_arch = "wasm32")]
pub use page_store::FileStore;
#[cfg(not(target_arch = "wasm32"))]
use process_store::ProcessStore;
#[cfg(any(windows, apple_host, target_arch = "wasm32", linux_host))]
pub(crate) use user_dirs::UserDataDirs;

/// The two directories a [`FileStore`] writes under.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataDirs {
    /// Where values that follow the user between machines live.
    pub roaming: PathBuf,
    /// Where values that belong to this machine live.
    pub local: PathBuf,
}

/// The current user's data directories for the application `app`:
/// `<data dir>/<app>` and `<local data dir>/<app>`, in the process's
/// container when it runs in one.
///
/// The base directories are the platform's own (`%APPDATA%` and
/// `%LOCALAPPDATA%` on Windows, including a redirected or synced folder;
/// `~/Library/Application Support` on macOS and inside the iOS app container;
/// `$XDG_DATA_HOME` on Linux, where both are the same directory). A
/// sandboxed process is answered its container's, never a folder its
/// sandbox keeps it from opening: a Flatpak's `~/.var/app/<id>/data`, the
/// macOS App Sandbox's `~/Library/Containers/<id>/Data/Library/Application
/// Support`, and a packaged Windows application's
/// `%LOCALAPPDATA%\Packages\<family name>\RoamingState` and `LocalState`.
/// `None` when the platform reports none, or when a Flatpak's description
/// could not be read. On wasm32 both roots are `app`, the prefix of the page
/// store's keys.
///
/// Reads the file system (a Flatpak's `/.flatpak-info`): off the owner
/// thread only. A host's store resolves it at its first call, which the
/// host runs on a thread of its own ([`DataStore::of_process`]).
#[must_use]
pub fn data_dirs(app: &AppDataDir) -> Option<DataDirs> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        container::data_dirs_in(
            &container::Container::of_process().ok()?,
            app.as_str(),
            &base_dirs(),
        )
    }
    #[cfg(target_arch = "wasm32")]
    {
        Some(DataDirs {
            roaming: PathBuf::from(app.as_str()),
            local: PathBuf::from(app.as_str()),
        })
    }
}

/// Where a platform keeps an application's values: a [`FileStore`] under
/// its data roots, or values in memory on a host with no disk of its own to
/// write to (headless, unless a test gives it a root).
///
/// Its calls are the [`FileStore`]'s: blocking on native targets, so the
/// host runs them off the owner thread (`flui-app`'s storage host: on the IO
/// runtime's blocking threads on FLUI's default pools, in the IO task on a
/// host's own IO pool), and futures on wasm32.
#[derive(Debug)]
pub struct DataStore {
    backing: Backing,
}

#[derive(Debug)]
enum Backing {
    Files(FileStore),
    Memory(MemoryStore),
    #[cfg(not(target_arch = "wasm32"))]
    OfProcess(ProcessStore),
}

/// The platform's data folders for the user, the container's for a
/// sandboxed or packaged process.
#[cfg(not(target_arch = "wasm32"))]
fn base_dirs() -> container::BaseDirs {
    container::BaseDirs {
        data: dirs::data_dir(),
        local: dirs::data_local_dir(),
        cache: dirs::cache_dir(),
    }
}

/// The store of `app` in the process's container; `None` when the platform
/// names no data folder. Blocks on the file system.
///
/// # Errors
///
/// The container could not be read (a Flatpak's description out of reach).
#[cfg(not(target_arch = "wasm32"))]
fn process_store(app: &AppDataDir) -> std::io::Result<Option<FileStore>> {
    let found = container::Container::of_process()?;
    let base = base_dirs();
    let Some(dirs) = container::data_dirs_in(&found, app.as_str(), &base) else {
        return Ok(None);
    };
    #[cfg(windows)]
    if matches!(found, container::Container::Package { .. }) {
        let before = container::Container::Sandbox(flui_platform::sandbox::Confinement::Unconfined);
        if let Some(earlier) = container::data_dirs_in(&before, app.as_str(), &base) {
            let dirs = container::roots_after_migration(earlier, dirs, &mut container::migrate);
            return Ok(Some(FileStore::new(dirs)));
        }
    }
    Ok(Some(FileStore::new(dirs)))
}

impl DataStore {
    /// The values under `dirs`, one file each.
    #[must_use]
    pub fn on_disk(dirs: DataDirs) -> Self {
        Self {
            backing: Backing::Files(FileStore::new(dirs)),
        }
    }

    /// The values of `app` under the process's own data folders
    /// ([`data_dirs`]), found at the store's first call, on the thread that
    /// makes it: the owner thread never reads the file system for them, and
    /// calls that arrive while one finds wait for it and take its outcome. A
    /// packaged Windows application's store kept under `%APPDATA%` before it
    /// was packaged is copied into the package's folders then, once: only
    /// into a root that holds no store, within a bound, nothing overwritten,
    /// one instance at a time (another waits for it, as long as it takes:
    /// the calls block the thread the host runs them on). A store
    /// that was not copied stays where it is and stays the store, the calls
    /// reading and writing it there: one whose copy failed is copied again
    /// at a later start, one past the bound never. A package folder that
    /// could not be read stays the store. A platform that names no data
    /// folder refuses every call, and a container that could not be read
    /// refuses the call and is read again at the next
    /// (`StorageError::Inaccessible`).
    #[cfg(not(target_arch = "wasm32"))]
    #[must_use]
    pub fn of_process(app: AppDataDir) -> Self {
        Self {
            backing: Backing::OfProcess(ProcessStore::new(app, Box::new(process_store))),
        }
    }

    /// [`of_process`](Self::of_process) whose store `find` finds, one find
    /// at a time, in place of the process's container: a test's stand-in
    /// for a first call that waits (another instance migrating) or fails.
    #[cfg(all(not(target_arch = "wasm32"), any(test, feature = "testing")))]
    #[must_use]
    pub fn found_by(
        app: AppDataDir,
        find: impl Fn(&AppDataDir) -> std::io::Result<Option<FileStore>> + Send + Sync + 'static,
    ) -> Self {
        Self {
            backing: Backing::OfProcess(ProcessStore::new(app, Box::new(find))),
        }
    }

    /// The values `store` keeps; clones of it see the same values.
    #[must_use]
    pub(crate) fn in_memory(store: MemoryStore) -> Self {
        Self {
            backing: Backing::Memory(store),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl DataStore {
    /// [`FileStore::read`].
    ///
    /// # Errors
    ///
    /// As [`FileStore::read`].
    pub fn read(
        &self,
        name: &flui_platform::StorageName,
        limit: u64,
    ) -> Result<flui_platform::StoredValue, flui_platform::StorageError> {
        match &self.backing {
            Backing::Files(store) => store.read(name, limit),
            Backing::Memory(store) => store.read(name, limit),
            Backing::OfProcess(store) => store.store()?.read(name, limit),
        }
    }

    /// [`FileStore::write`].
    ///
    /// # Errors
    ///
    /// As [`FileStore::write`].
    pub fn write(
        &self,
        name: &flui_platform::StorageName,
        bytes: &[u8],
        mode: flui_platform::WriteMode,
    ) -> Result<flui_platform::StoredVersion, flui_platform::StorageError> {
        match &self.backing {
            Backing::Files(store) => store.write(name, bytes, mode),
            Backing::Memory(store) => store.write(name, bytes, mode),
            Backing::OfProcess(store) => store.store()?.write(name, bytes, mode),
        }
    }

    /// [`FileStore::copy_aside`].
    ///
    /// # Errors
    ///
    /// As [`FileStore::copy_aside`].
    pub fn copy_aside(
        &self,
        name: &flui_platform::StorageName,
    ) -> Result<flui_platform::CopiedAside, flui_platform::StorageError> {
        match &self.backing {
            Backing::Files(store) => store.copy_aside(name),
            Backing::Memory(store) => store.copy_aside(name),
            Backing::OfProcess(store) => store.store()?.copy_aside(name),
        }
    }
}

#[cfg(target_arch = "wasm32")]
impl DataStore {
    /// [`FileStore::read`].
    ///
    /// # Errors
    ///
    /// As [`FileStore::read`].
    pub async fn read(
        &self,
        name: &flui_platform::StorageName,
        limit: u64,
    ) -> Result<flui_platform::StoredValue, flui_platform::StorageError> {
        match &self.backing {
            Backing::Files(store) => store.read(name, limit).await,
            Backing::Memory(store) => store.read(name, limit),
        }
    }

    /// [`FileStore::write`].
    ///
    /// # Errors
    ///
    /// As [`FileStore::write`].
    pub async fn write(
        &self,
        name: &flui_platform::StorageName,
        bytes: &[u8],
        mode: flui_platform::WriteMode,
    ) -> Result<flui_platform::StoredVersion, flui_platform::StorageError> {
        match &self.backing {
            Backing::Files(store) => store.write(name, bytes, mode).await,
            Backing::Memory(store) => store.write(name, bytes, mode),
        }
    }

    /// [`FileStore::copy_aside`].
    ///
    /// # Errors
    ///
    /// As [`FileStore::copy_aside`].
    pub async fn copy_aside(
        &self,
        name: &flui_platform::StorageName,
    ) -> Result<flui_platform::CopiedAside, flui_platform::StorageError> {
        match &self.backing {
            Backing::Files(store) => store.copy_aside(name).await,
            Backing::Memory(store) => store.copy_aside(name),
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use flui_platform::{AppDataDir, StorageName};

    use super::{DataDirs, DataStore, FileStore, container};

    /// Two calls arrive while another instance holds the migration's lock:
    /// the second waits for the first's find instead of migrating too, and
    /// both answer from the new root once the lock is let go of.
    #[test]
    fn calls_that_arrive_while_the_store_is_found_wait_for_one_find_and_one_migration() {
        let scratch = tempfile::tempdir().expect("a scratch folder");
        let earlier = DataDirs {
            roaming: scratch.path().join("old"),
            local: scratch.path().join("old-local"),
        };
        std::fs::create_dir_all(&earlier.roaming).expect("the old store");
        std::fs::write(earlier.roaming.join("notes"), b"kept").expect("a kept value");
        let dirs = DataDirs {
            roaming: scratch.path().join("new"),
            local: scratch.path().join("new-local"),
        };
        let held = container::lock_migration(&container::migration_lock(&dirs.local))
            .expect("another instance holds the lock");
        let finds = Arc::new(AtomicUsize::new(0));
        let (finding, found_started) = std::sync::mpsc::channel();
        let counting = Arc::clone(&finds);
        let new_roaming = dirs.roaming.clone();
        let store = Arc::new(DataStore::found_by(
            AppDataDir::try_new("app").expect("a name"),
            move |_| {
                counting.fetch_add(1, Ordering::Relaxed);
                let _ = finding.send(());
                let used = container::roots_after_migration(
                    earlier.clone(),
                    dirs.clone(),
                    &mut container::migrate,
                );
                Ok(Some(FileStore::new(used)))
            },
        ));
        let name = StorageName::from_static("notes");
        let read = |store: Arc<DataStore>| {
            std::thread::spawn(move || store.read(&name, 64).map(|stored_value| stored_value.bytes))
        };
        let first = read(Arc::clone(&store));
        found_started.recv().expect("the first call finds");
        let second = read(Arc::clone(&store));
        assert!(
            found_started
                .recv_timeout(std::time::Duration::from_millis(300))
                .is_err(),
            "the second call does not find on its own"
        );
        drop(held);
        for call in [first, second] {
            assert_eq!(
                call.join().expect("the call returned"),
                Ok(Some(b"kept".to_vec())),
                "answered from the new root"
            );
        }
        assert_eq!(finds.load(Ordering::Relaxed), 1, "one find, one migration");
        assert!(
            new_roaming.join("notes").exists(),
            "the store was copied over"
        );
    }
}
