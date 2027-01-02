//! The answers a client keeps between requests, on the disk (ADR-0612 §3).
//!
//! What may be kept and how long it holds is `flui_platform::http`'s to say; here is where it lies.
//! Every call blocks on the disk, and runs on one of the client's threads. A disk that refuses keeps
//! nothing and fails no request.

mod file;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use flui_foundation::sync::CrossThreadMutex;
use flui_platform::http::{HttpUrl, KeptHead};
use sha2::{Digest as _, Sha256};

use self::file::AppendOutcome;

/// The longest body that is kept.
pub(super) const LONGEST: usize = 16 * 1024 * 1024;

/// The part of the limit that one answer may take: a picture that takes more would send away more
/// than it is worth.
const OF_THE_LIMIT: u64 = 8;

/// The renewals that wait or are under way at once. What is out of date past them goes first again,
/// and is renewed at a later request.
const MOST_RENEWALS: usize = 256;

/// How often the time of a file says that it was used.
const USED: Duration = Duration::from_hours(1);

/// After how long a file nobody finished is a killed process's.
const LEFT_BEHIND: Duration = Duration::from_hours(1);

/// What a file has at the end of its name until it is whole.
const UNFINISHED: &str = "part";

/// What finds the folder: `None` where the system names none.
type FindFolder = Box<dyn Fn() -> Option<PathBuf> + Send + Sync>;

/// The name of an address's file: a hash, since an address may hold a signature or a token.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct Name([u8; 32]);

impl Name {
    pub(super) fn of(url: &HttpUrl) -> Self {
        Self(Sha256::digest(url.as_str().as_bytes()).into())
    }

    fn in_folder(self, folder: &Path) -> PathBuf {
        use std::fmt::Write as _;

        let mut name = String::with_capacity(2 * self.0.len());
        for byte in self.0 {
            write!(name, "{byte:02x}").expect("BUG: a string takes what is written to it");
        }
        folder.join(name)
    }
}

/// An answer that was found: its head and its whole body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CachedResponse {
    pub(super) head: KeptHead,
    pub(super) body: Vec<u8>,
    pub(super) digest: BodyDigest,
}

/// The SHA-256 of a body: which one a server confirms, when another took its place meanwhile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct BodyDigest([u8; 32]);

/// The time between two forgettings: what was asked for before one is not kept after it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Era(u64);

/// The answers of one application, in a folder of theirs.
///
/// A client is given them ([`HttpRequest::keep`](flui_platform::http::HttpRequest::keep) says which
/// request may be answered from there).
pub struct KeptAnswers {
    find: FindFolder,
    /// Found at the first call, which may read the disk for it.
    folder: OnceLock<Option<PathBuf>>,
    /// The most bytes all of them take.
    limit: u64,
    /// Read where a request is made, which waits for no disk: hence beside the lock.
    era: AtomicU64,
    /// Held while a file takes its name, and while the era ends.
    naming: CrossThreadMutex<()>,
    state: CrossThreadMutex<State>,
}

#[derive(Default)]
struct State {
    folder_usage: FolderUsage,
    /// The answers being renewed behind one that went first.
    #[expect(
        clippy::disallowed_types,
        reason = "keyed by hashes, at most 256 of them"
    )]
    renewing: std::collections::HashSet<Name>,
}

/// The bytes in the folder, as far as this process knows.
#[derive(Clone, Copy, Default)]
enum FolderUsage {
    /// To be listed by the next write.
    #[default]
    Unknown,
    /// A thread lists them, and these came since.
    BeingListed(u64),
    Known(u64),
}

impl KeptAnswers {
    /// The answers in the folder that `find` names, `limit` bytes at most and none for 0. `find` is
    /// asked once, on a thread of the client's, and may block; where it names none, nothing is
    /// kept.
    #[must_use]
    pub fn new(limit: u64, find: impl Fn() -> Option<PathBuf> + Send + Sync + 'static) -> Self {
        Self {
            find: Box::new(find),
            folder: OnceLock::new(),
            limit,
            era: AtomicU64::new(0),
            naming: CrossThreadMutex::default(),
            state: CrossThreadMutex::default(),
        }
    }

    fn folder(&self) -> Option<&Path> {
        self.folder.get_or_init(&self.find).as_deref()
    }

    /// Whether the application wants any kept. Where it wants none, those of an earlier run are to be
    /// [forgotten](Self::forget).
    pub(super) fn keeps_any(&self) -> bool {
        self.limit > 0
    }

    /// The longest body that is kept.
    pub(super) fn longest(&self) -> usize {
        usize::try_from(self.limit / OF_THE_LIMIT).map_or(LONGEST, |part| part.min(LONGEST))
    }

    /// What is kept under `name`; a file that is not whole is removed.
    pub(super) fn look(&self, name: Name) -> Option<CachedResponse> {
        let path = name.in_folder(self.folder()?);
        let opened = match file::read(&path) {
            Ok(Some(opened)) => opened,
            Ok(None) => {
                said(fs::remove_file(&path), "a broken answer stays");
                return None;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
            Err(error) => {
                said(Err(error), "a kept answer is not read");
                return None;
            }
        };
        if (opened.used.elapsed()).is_ok_and(|since| since > USED) {
            said(file::touch(&path), "a kept answer's use is not noted");
        }
        Some(opened.found)
    }

    /// Keep `body` under `head`, unless all was forgotten since `era`.
    pub(super) fn keep(&self, name: Name, head: &KeptHead, body: &[u8], era: Era) {
        let is_worth_it = self.keeps_any() && body.len() <= self.longest();
        let Some(folder) = self.folder().filter(|_| is_worth_it) else {
            return;
        };
        let kept = file::write(folder, head, body).and_then(|whole| {
            let Some((file, bytes)) = whole else {
                return Ok(None);
            };
            // Under the lock, so that none takes its name behind a forgetting's back.
            let _naming = self.naming.lock();
            if self.era() != era {
                return Ok(None);
            }
            file.persist(name.in_folder(folder))
                .map(|_| Some(bytes))
                .map_err(|refused| refused.error)
        });
        match kept {
            Ok(Some(bytes)) => self.grew_by(bytes),
            Ok(None) => {}
            Err(error) => said(Err(error), "an answer is not kept"),
        }
    }

    /// The answer under `name` holds still, by `head`, if its body is the one of `digest` still:
    /// another request may have brought a new one meanwhile.
    ///
    /// The bytes it took are the caller's to [count](Self::grew_by) once nobody waits: that may list
    /// the folder.
    pub(super) fn renew(&self, name: Name, head: &KeptHead, digest: BodyDigest) -> Option<u64> {
        let path = name.in_folder(self.folder()?);
        match file::append_head(&path, head, digest) {
            Ok(AppendOutcome::Behind(bytes)) => return Some(bytes),
            Ok(AppendOutcome::ToAnother) => {}
            // The next request loads it anew.
            Ok(AppendOutcome::Full) => self.remove(name),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => said(Err(error), "a kept answer is not renewed"),
        }
        None
    }

    /// Nothing is kept under `name` any more.
    pub(super) fn remove(&self, name: Name) {
        let Some(folder) = self.folder() else {
            return;
        };
        match fs::remove_file(name.in_folder(folder)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            removed => said(removed, "an outdated answer stays"),
        }
    }

    pub(super) fn era(&self) -> Era {
        Era(self.era.load(Ordering::SeqCst))
    }

    /// Remove them all; what is on its way since before is not kept.
    ///
    /// # Errors
    ///
    /// The first file that could not be removed; the others are gone.
    pub(super) fn forget(&self) -> io::Result<()> {
        {
            // Under the lock, so that a file that takes its name now is there to be removed.
            let _naming = self.naming.lock();
            self.era.fetch_add(1, Ordering::SeqCst);
        }
        let removed = self.folder().map_or(Ok(()), remove_all);
        let folder_usage = &mut self.state.lock().folder_usage;
        if let FolderUsage::Known(_) = folder_usage {
            *folder_usage = FolderUsage::Unknown;
        }
        removed
    }

    /// Takes the renewal of `name`; `false` while another is under way, or too many are.
    pub(super) fn begin_renewal(&self, name: Name) -> bool {
        let mut state = self.state.lock();
        state.renewing.len() < MOST_RENEWALS && state.renewing.insert(name)
    }

    pub(super) fn end_renewal(&self, name: Name) {
        self.state.lock().renewing.remove(&name);
    }

    /// Another `written` bytes are in the folder: past the limit the answers used longest ago go, down
    /// to nine tenths of it, so that the next write does not list the folder again.
    pub(super) fn grew_by(&self, written: u64) {
        let Some(folder) = self.folder() else {
            return;
        };
        {
            let folder_usage = &mut self.state.lock().folder_usage;
            match folder_usage {
                FolderUsage::BeingListed(since) => {
                    *since = since.saturating_add(written);
                    return;
                }
                FolderUsage::Known(known) if known.saturating_add(written) <= self.limit => {
                    *known += written;
                    return;
                }
                FolderUsage::Unknown | FolderUsage::Known(_) => {
                    *folder_usage = FolderUsage::BeingListed(0);
                }
            }
        }
        // Outside the lock, and by one thread: the others leave their bytes.
        let listed = entries(folder).map(|entries| make_room(entries, self.limit));
        let mut state = self.state.lock();
        state.folder_usage = match (listed, state.folder_usage) {
            // What came while it was listed may be counted twice, never not at all.
            (Ok(taken), FolderUsage::BeingListed(since)) => {
                FolderUsage::Known(taken.saturating_add(since))
            }
            (Ok(taken), _) => FolderUsage::Known(taken),
            (Err(error), _) => {
                said(Err(error), "the kept answers are not listed");
                FolderUsage::Unknown
            }
        };
    }
}

impl std::fmt::Debug for KeptAnswers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeptAnswers")
            .field("folder", &self.folder)
            .field("limit", &self.limit)
            .finish_non_exhaustive()
    }
}

/// A file of the folder.
struct Entry {
    path: PathBuf,
    bytes: u64,
    used: SystemTime,
}

/// The files of `folder`; one that is not there has none.
fn entries(folder: &Path) -> io::Result<Vec<Entry>> {
    let listed = match fs::read_dir(folder) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        listed => listed?,
    };
    let entry = |entry: io::Result<fs::DirEntry>| {
        let entry = entry.ok()?;
        let about = entry.metadata().ok()?;
        about.is_file().then(|| Entry {
            path: entry.path(),
            bytes: about.len(),
            used: about.modified().unwrap_or(SystemTime::UNIX_EPOCH),
        })
    };
    Ok(listed.filter_map(entry).collect())
}

/// Removes every file of `folder`.
///
/// # Errors
///
/// The first that could not be removed; the others are gone.
fn remove_all(folder: &Path) -> io::Result<()> {
    let mut first_failure = Ok(());
    for entry in entries(folder)? {
        match fs::remove_file(entry.path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                first_failure = first_failure.and(Err(error));
            }
            _ => {}
        }
    }
    first_failure
}

/// Removes what a killed process left and, past `limit` bytes, the answers used longest ago; the
/// bytes that stay.
fn make_room(mut entries: Vec<Entry>, limit: u64) -> u64 {
    entries.retain(|entry| {
        let is_left_behind = entry.path.extension().is_some_and(|end| end == UNFINISHED)
            && (entry.used.elapsed()).is_ok_and(|since| since > LEFT_BEHIND);
        !(is_left_behind && fs::remove_file(&entry.path).is_ok())
    });
    let mut taken = entries.iter().map(|entry| entry.bytes).sum::<u64>();
    if taken <= limit {
        return taken;
    }
    entries.sort_unstable_by_key(|entry| entry.used);
    for entry in entries {
        if taken <= limit / 10 * 9 {
            break;
        }
        if fs::remove_file(&entry.path).is_ok() {
            taken -= entry.bytes;
        }
    }
    taken
}

/// The disk refused: nothing depends on it but the next start's speed.
fn said(done: io::Result<()>, what: &'static str) {
    if let Err(error) = done {
        tracing::debug!(%error, "{what}");
    }
}

#[cfg(test)]
mod tests;
