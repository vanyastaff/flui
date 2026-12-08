//! [`read_bounded`]: the bytes of a local file, read without blocking on
//! what is not a regular file and without reading past a limit.
//!
//! The one reader of local files for content: [`DirectoryAssets`](crate::assets::DirectoryAssets)
//! reads an asset through it, and the image cache reads an image file
//! through it. On the web, where there is no file system, a read answers
//! [`ReadError::Io`].

use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::task::Poll;

/// How many bytes one poll of a read takes from the file.
const READ_CHUNK: usize = 64 * 1024;

/// Why a local file could not be read.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ReadError {
    /// No file is at the path, or a directory on the path is missing.
    #[error("no file at this path")]
    NotFound,
    /// The path names something other than a regular file: a directory, a
    /// FIFO, a device.
    #[error("the path is not a regular file")]
    NotAFile,
    /// The file is longer than the read's limit; its bytes past the limit
    /// were not read.
    #[error("the file is over the {limit}-byte limit")]
    TooLarge {
        /// The limit the read set.
        limit: u64,
    },
    /// The platform's reader failed.
    #[error("reading the file failed: {0}")]
    Io(#[source] std::io::Error),
}

/// The refusal a failed open or read answers: a missing file or a missing
/// directory on its path is [`NotFound`](ReadError::NotFound), anything else
/// [`Io`](ReadError::Io).
fn failed(error: std::io::Error) -> ReadError {
    if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) {
        ReadError::NotFound
    } else {
        ReadError::Io(error)
    }
}

/// The bytes of the regular file at `path`, at most `limit` of them.
///
/// The read opens only a regular file (on Unix the open does not block, so a
/// FIFO is refused without waiting for a writer), checks its length against
/// `limit` before it allocates, and reads it one chunk per poll, yielding
/// between chunks, so a dropped read stops at the next one. The reads block
/// for as long as the disk does: the future belongs on an IO lane.
pub async fn read_bounded(path: impl Into<PathBuf>, limit: u64) -> Result<Vec<u8>, ReadError> {
    let path = path.into();
    let mut file = open_regular_file(&path)
        .map_err(failed)?
        .ok_or(ReadError::NotAFile)?;
    let length = file.metadata().map_err(failed)?.len();
    if length > limit {
        return Err(ReadError::TooLarge { limit });
    }
    // The metadata length is a hint, not a bound: the file can grow while it
    // is read, so every chunk is checked against the limit, and a length the
    // process cannot hold is an error, not an abort.
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(usize::try_from(length).unwrap_or(usize::MAX))
        .map_err(|_| ReadError::Io(ErrorKind::OutOfMemory.into()))?;
    // A length of 0 may be a file whose size the system does not report
    // (procfs, some FUSE file systems): it is read in whole chunks too.
    let chunk_len = match usize::try_from(length) {
        Ok(0) | Err(_) => READ_CHUNK,
        Ok(len) => len.saturating_add(1).min(READ_CHUNK),
    };
    let mut chunk = vec![0_u8; chunk_len];
    loop {
        let read = match file.read(&mut chunk) {
            Ok(0) => return Ok(bytes),
            Ok(read) => read,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => return Err(failed(error)),
        };
        let total = u64::try_from(bytes.len().saturating_add(read)).unwrap_or(u64::MAX);
        if total > limit {
            return Err(ReadError::TooLarge { limit });
        }
        bytes.extend_from_slice(&chunk[..read]);
        yield_now().await;
    }
}

/// The file at `path` open for reading, or `None` when it is not a regular
/// file (a directory, a FIFO, a device).
///
/// Opening a FIFO or a device can block until another party acts, and a read
/// runs on a shared IO lane. On Unix the open does not block
/// (`O_NONBLOCK`, which a regular file's reads ignore), and the open file is
/// what is checked, so a path swapped for a FIFO between a check and the
/// open is refused too. Elsewhere the path is checked before it is opened
/// and the open file again after.
fn open_regular_file(path: &Path) -> std::io::Result<Option<File>> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    #[cfg(not(unix))]
    if !std::fs::metadata(path)?.is_file() {
        return Ok(None);
    }
    let file = options.open(path)?;
    Ok(file.metadata()?.is_file().then_some(file))
}

/// Pending once, waking itself: whoever polls the read gets a turn to drop
/// it between chunks.
fn yield_now() -> impl Future<Output = ()> {
    let mut yielded = false;
    std::future::poll_fn(move |ctx| {
        if yielded {
            Poll::Ready(())
        } else {
            yielded = true;
            ctx.waker().wake_by_ref();
            Poll::Pending
        }
    })
}
