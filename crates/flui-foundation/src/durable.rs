//! File contents and names that outlast a power loss.
//!
//! What a program writes, and the name a file is created or renamed to, wait in the system's memory
//! until they are synced. A file replaced safely is synced ([`sync_file`]), renamed over the old one,
//! and its folder is synced ([`sync_folder`]): after a power loss the name holds the old contents or
//! the new, whole.

use std::fs::File;
use std::io;
use std::path::Path;

/// Put what was written to `file` on the disk before returning.
///
/// This is [`File::sync_all`], except where an Apple system's full sync (`F_FULLFSYNC`, which has the
/// drive empty its own cache) is not to be had: a network share refuses it, and its files are synced
/// as `fsync` can.
///
/// # Errors
///
/// What the system reports: the disk is full, or it failed.
pub fn sync_file(file: &File) -> io::Result<()> {
    let synced = file.sync_all();
    #[cfg(target_vendor = "apple")]
    if synced
        .as_ref()
        .is_err_and(|error| error.raw_os_error() == Some(rustix::io::Errno::NOTSUP.raw_os_error()))
    {
        return Ok(rustix::fs::fsync(file)?);
    }
    synced
}

/// Put the names in `folder` on the disk before returning, on Unix, where they are the folder's own
/// data: a file created or renamed there keeps its name.
///
/// The files already have their names. A folder that cannot be opened or synced (one a sandbox lends,
/// a file system without the call) leaves only that less certain, so its failure is logged and is no
/// answer.
pub fn sync_folder(folder: &Path) {
    #[cfg(unix)]
    if let Err(error) = File::open(folder).and_then(|folder| sync_file(&folder)) {
        tracing::debug!(%error, "syncing the names in a folder failed");
    }
    #[cfg(not(unix))]
    let _ = folder;
}
