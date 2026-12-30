//! The storage position of the headless host: a disk root a test names, or
//! values in memory, never the user's data directories.

use flui_platform::AppDataDir;

use super::{DataDirs, DataStore};
use crate::host;
use crate::owner::headless::HeadlessLoop;
#[cfg(feature = "scripted")]
use crate::{host::Host, platform::HostPlatform};

/// Where a headless platform keeps an application's values: under the root
/// [`HostPlatform::with_data_root`] names, else in the platform's memory.
#[derive(Debug)]
pub struct HeadlessData;

impl HeadlessData {
    /// The store of `app` on the headless loop `owner`: under its root, else
    /// in its memory.
    fn store(owner: &HeadlessLoop, app: &AppDataDir) -> DataStore {
        owner.with_state(|state| match &state.data_root {
            Some(root) => DataStore::on_disk(DataDirs {
                roaming: root.join("roaming").join(app.as_str()),
                local: root.join("local").join(app.as_str()),
            }),
            None => DataStore::in_memory(state.memory.entry(app.clone()).or_default().clone()),
        })
    }
}

impl host::Storage<HeadlessLoop> for HeadlessData {
    fn data_store(owner: &HeadlessLoop, app: &AppDataDir) -> Option<DataStore> {
        Some(Self::store(owner, app))
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn cache_folder(owner: &HeadlessLoop, app: &AppDataDir) -> Option<super::CacheFolder> {
        owner.with_state(|state| {
            let root = state.data_root.as_ref()?;
            Some(super::CacheFolder::at(
                root.join("cache").join(app.as_str()),
            ))
        })
    }
}

#[cfg(feature = "scripted")]
impl<H: Host<Loop = HeadlessLoop>> HostPlatform<H> {
    /// Keep each application's values on disk under `root`, in
    /// `<root>/roaming/<app>` and `<root>/local/<app>`, and what may be lost in
    /// `<root>/cache/<app>`, for a test that reads
    /// back the bytes written. Without it the values stay in this platform's
    /// memory for as long as it lives; a headless platform never writes to
    /// the user's data directories.
    #[must_use]
    pub fn with_data_root(self, root: impl Into<std::path::PathBuf>) -> Self {
        let root: std::path::PathBuf = root.into();
        self.owner()
            .with_state(|state| state.data_root = Some(root));
        self
    }

    /// The store [`OwnerPlatform::data_store`](crate::OwnerPlatform::data_store)
    /// answers for `app` once this platform runs, reached before the run: a
    /// test seeds what the application finds, or reads back what it wrote,
    /// on the platform it hands the application.
    #[must_use]
    pub fn data_store(&self, app: &AppDataDir) -> DataStore {
        HeadlessData::store(self.owner(), app)
    }
}
