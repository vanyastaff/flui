//! [`DirectoryAssets`]: an [`AssetSource`] over a directory of files.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::{AssetFuture, AssetKey, AssetLoadError, AssetSource};
use crate::file::{FileReadError, read_bounded};

/// Reads asset `key` from the file `<root>/<key>`: the `flui_assets/`
/// directory beside a desktop executable or inside an Apple bundle, the
/// project root of a development run, or a test's own directory
/// (ADR-0384 §3–§5).
///
/// A read is [`read_bounded`]: only a regular file, its length checked
/// against the limit before it allocates, one chunk per poll.
#[derive(Clone)]
pub struct DirectoryAssets {
    root: Arc<Path>,
}

impl DirectoryAssets {
    /// A source whose asset `key` is the file `<root>/<key>`.
    #[must_use]
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: Arc::from(root.into()),
        }
    }

    /// The file asset `key` is read from. An [`AssetKey`] has no empty,
    /// `.` or `..` segment and no `\` or `:`, so the path stays under the
    /// root on every platform.
    fn path_of(&self, key: &AssetKey) -> PathBuf {
        let mut path = self.root.to_path_buf();
        path.extend(key.segments());
        path
    }
}

impl AssetSource for DirectoryAssets {
    fn load(&self, key: &AssetKey, limit: u64) -> AssetFuture<Vec<u8>> {
        let path = self.path_of(key);
        let key = key.clone();
        Box::pin(async move {
            read_bounded(path, limit)
                .await
                .map_err(|error| asset_error(key, error))
        })
    }
}

impl fmt::Debug for DirectoryAssets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DirectoryAssets")
            .field("root", &self.root)
            .finish()
    }
}

/// The error [`read_bounded`] answers, as a read of asset `key`.
fn asset_error(key: AssetKey, error: FileReadError) -> AssetLoadError {
    match error {
        FileReadError::NotFound => AssetLoadError::NotFound { key },
        FileReadError::NotAFile => AssetLoadError::NotAFile { key },
        FileReadError::TooLarge { limit } => AssetLoadError::TooLarge { key, limit },
        FileReadError::Io(source) => AssetLoadError::Io { key, source },
    }
}
