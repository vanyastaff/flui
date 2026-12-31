//! Where an application keeps what may be lost.

use std::path::PathBuf;

use flui_platform::AppDataDir;

use super::{base_dirs, container};

/// An application's folder for what may be lost: a backup leaves it out, and
/// the system may empty it.
///
/// `$XDG_CACHE_HOME`, `~/Library/Caches`, `%LOCALAPPDATA%` or Android's
/// `cache`, and a sandboxed or packaged process's own one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CacheFolder(Place);

#[derive(Clone, Debug, PartialEq, Eq)]
enum Place {
    At(PathBuf),
    /// In the container of this process, which reading the disk tells.
    OfProcess(AppDataDir),
}

impl CacheFolder {
    /// The folder `path`.
    #[must_use]
    pub fn at(path: PathBuf) -> Self {
        Self(Place::At(path))
    }

    /// The folder of `app` among the current user's.
    #[must_use]
    pub fn of_process(app: AppDataDir) -> Self {
        Self(Place::OfProcess(app))
    }

    /// Its path, whether or not it exists; `None` where the system names
    /// none. May read the disk: off the owner thread only.
    #[must_use]
    pub fn path(&self) -> Option<PathBuf> {
        match &self.0 {
            Place::At(path) => Some(path.clone()),
            Place::OfProcess(app) => container::cache_dir_in(
                &container::Container::of_process().ok()?,
                app.as_str(),
                &base_dirs(),
            ),
        }
    }
}
