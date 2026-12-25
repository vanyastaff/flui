//! Secrets in files, sealed by a key the system holds and the process never
//! sees: how Windows and Android keep them.
//!
//! One file a secret, in a folder of the application's own. A copy of it opens
//! where the key is: on this device, and on Windows on another machine of a
//! domain that roams its users' keys. A write replaces the file in one step, so
//! a process that ends in the middle leaves the old secret or the new one.

use std::fs::{self, File, OpenOptions};
use std::hash::{BuildHasher as _, Hasher as _};
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};

use flui_platform::SystemFailure;

use super::lane::SecretStore;
use super::{SecretBytes, SecretChange, SecretError, SecretName, SecretRead};

/// The most a seal adds to the bytes it seals; a longer file was not written
/// here.
const MAX_OVERHEAD: usize = 4 * 1024;

/// A key the system holds for the application.
pub(crate) trait Seal: Send + Sync + 'static {
    /// `secret` as only this key opens it, and only under `name`.
    fn seal(&self, name: &SecretName, secret: &SecretBytes) -> Result<Vec<u8>, SecretError>;

    /// What [`Self::seal`] sealed under `name`.
    ///
    /// # Errors
    ///
    /// [`SecretError::Unreadable`] for bytes this key does not open.
    fn open(&self, name: &SecretName, sealed: &[u8]) -> Result<SecretBytes, SecretError>;
}

/// [`SecretStore`] over the files in `folder`, sealed by `seal`.
pub(crate) struct SealedFiles<S> {
    folder: Result<PathBuf, SecretError>,
    seal: S,
}

impl<S: Seal> SealedFiles<S> {
    /// The files in `folder`, made as the first is written; where the system
    /// names no folder, every request answers why.
    pub(crate) fn new(folder: Result<PathBuf, SecretError>, seal: S) -> Self {
        Self { folder, seal }
    }

    /// The folder, and the file of the secret `name` in it. The first letters
    /// keep a name such as `con` from being a device of Windows.
    fn file(&self, name: &SecretName) -> Result<(&Path, PathBuf), SecretError> {
        let folder = self.folder.as_deref().map_err(|error| *error)?;
        Ok((folder, folder.join(format!("s.{}.secret", name.as_str()))))
    }
}

/// Put `sealed` in the place of `file`, a file of `folder`.
fn replace(folder: &Path, file: &Path, sealed: &[u8]) -> io::Result<()> {
    fs::create_dir_all(folder)?;
    let (path, mut unfinished) = loop {
        let path = beside(file, &format!("{:0MARK_LEN$x}", random()));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(made) => break (path, made),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    };
    let written = unfinished
        .write_all(sealed)
        .and_then(|()| unfinished.sync_all());
    drop(unfinished);
    written
        .and_then(|()| fs::rename(&path, file))
        .inspect_err(|_| {
            let _ = fs::remove_file(&path);
        })?;
    kept(folder)
}

/// Remove `file` of `folder` and what a write of it that never ended left.
fn forget(folder: &Path, file: &Path) -> io::Result<()> {
    let unfinished = beside(file, "");
    // The names alone: the folder's own path need not be text.
    let name = |path: &Path| path.file_name()?.to_str().map(str::to_owned);
    let unfinished = name(&unfinished);
    let is_unfinished = |path: &Path| {
        name(path)
            .as_deref()
            .zip(unfinished.as_deref())
            .and_then(|(path, unfinished)| path.strip_prefix(unfinished))
            .is_some_and(|mark| {
                mark.len() == MARK_LEN && mark.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
    };
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let path = entry?.path();
        if path == file || is_unfinished(&path) {
            match fs::remove_file(&path) {
                // Another process of the application was first.
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                removed => removed?,
            }
        }
    }
    kept(folder)
}

/// Bring the names in `folder` to the disk, where a folder opens as a file.
fn kept(folder: &Path) -> io::Result<()> {
    if cfg!(unix) {
        File::open(folder)?.sync_all()?;
    }
    Ok(())
}

/// How many hexadecimal digits tell a write that has not ended from others.
const MARK_LEN: usize = 16;

/// The path of a write of `file` that has not ended, told from others by
/// `mark`. No secret's name makes the whole of it, since a secret's file ends
/// in `.secret`, but one can begin like it (`session.secret-2`).
fn beside(file: &Path, mark: &str) -> PathBuf {
    let mut path = file.as_os_str().to_owned();
    path.push("-");
    path.push(mark);
    PathBuf::from(path)
}

/// A number no other write uses: the hasher's keys are random.
fn random() -> u64 {
    std::hash::RandomState::new().build_hasher().finish()
}

pub(crate) fn failed(error: &io::Error) -> SecretError {
    SecretError::Failed(
        error
            .raw_os_error()
            .map_or(SystemFailure::MalformedAnswer, SystemFailure::Os),
    )
}

impl<S: Seal> SecretStore for SealedFiles<S> {
    async fn read(&self, name: &SecretName) -> SecretRead {
        let (_, file) = self.file(name)?;
        let file = match File::open(file) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(failed(&error)),
        };
        let longest = SecretBytes::MAX_LEN + MAX_OVERHEAD;
        let mut sealed = Vec::new();
        file.take(longest as u64 + 1)
            .read_to_end(&mut sealed)
            .map_err(|error| failed(&error))?;
        if sealed.len() > longest {
            return Err(SecretError::Unreadable);
        }
        self.seal.open(name, &sealed).map(Some)
    }

    async fn write(&self, name: &SecretName, secret: &SecretBytes) -> SecretChange {
        let (folder, file) = self.file(name)?;
        let sealed = self.seal.seal(name, secret)?;
        replace(folder, &file, &sealed).map_err(|error| failed(&error))
    }

    async fn remove(&self, name: &SecretName) -> SecretChange {
        let (folder, file) = self.file(name)?;
        forget(folder, &file).map_err(|error| failed(&error))
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{MAX_OVERHEAD, Seal, SealedFiles, SecretStore as _};
    use crate::secrets::{SecretBytes, SecretError, SecretName};

    const SESSION: SecretName = SecretName::from_static("session");
    const DEVICE: SecretName = SecretName::from_static("con");

    /// A key that only turns the bytes over and names what it sealed.
    struct Turned;

    impl Seal for Turned {
        fn seal(&self, name: &SecretName, secret: &SecretBytes) -> Result<Vec<u8>, SecretError> {
            let turned = secret.expose().iter().map(|byte| !byte);
            Ok(name.as_str().bytes().chain([0]).chain(turned).collect())
        }

        fn open(&self, name: &SecretName, sealed: &[u8]) -> Result<SecretBytes, SecretError> {
            let sealed = sealed
                .strip_prefix(name.as_str().as_bytes())
                .and_then(|rest| rest.strip_prefix(&[0]))
                .ok_or(SecretError::Unreadable)?;
            let secret: Vec<u8> = sealed.iter().map(|byte| !byte).collect();
            Ok(secret.into())
        }
    }

    fn now<T>(answer: impl Future<Output = T>) -> T {
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        match std::pin::pin!(answer).poll(&mut context) {
            std::task::Poll::Ready(answer) => answer,
            std::task::Poll::Pending => panic!("a file answers at once"),
        }
    }

    fn read(
        files: &SealedFiles<Turned>,
        name: &SecretName,
    ) -> Result<Option<Vec<u8>>, SecretError> {
        now(files.read(name)).map(|secret| secret.map(|secret| secret.expose().to_vec()))
    }

    fn names(folder: &Path) -> Vec<String> {
        let entries = std::fs::read_dir(folder).expect("the folder");
        let mut names: Vec<_> = entries
            .map(|entry| entry.expect("an entry").file_name())
            .map(|name| name.into_string().expect("ASCII"))
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_secret_is_kept_sealed_replaced_whole_and_removed() {
        let home = tempfile::tempdir().expect("a folder");
        let folder = home.path().join("made/when/first/written");
        let files = SealedFiles::new(Ok(folder.clone()), Turned);
        assert_eq!(read(&files, &SESSION), Ok(None));
        assert_eq!(now(files.remove(&SESSION)), Ok(()), "nothing is there");

        for value in ["a longer first value", "token", ""] {
            assert_eq!(now(files.write(&SESSION, &value.to_owned().into())), Ok(()));
            assert_eq!(read(&files, &SESSION), Ok(Some(value.into())));
        }
        assert_eq!(
            now(files.write(&DEVICE, &"other".to_owned().into())),
            Ok(())
        );
        assert_eq!(names(&folder), ["s.con.secret", "s.session.secret"]);

        // A process that ended in the middle of a write leaves the old value.
        let half = folder.join("s.session.secret-00112233445566ff");
        std::fs::write(half, "half").expect("written");
        // Names that begin as that file does are other secrets.
        let near = ["session.secret-2", "session.secret-00112233445566ff"];
        for name in near {
            let name = SecretName::from_static(name);
            assert_eq!(now(files.write(&name, &"near".to_owned().into())), Ok(()));
        }
        assert_eq!(read(&files, &SESSION), Ok(Some(Vec::new())));
        assert_eq!(now(files.remove(&SESSION)), Ok(()));
        assert_eq!(
            names(&folder),
            [
                "s.con.secret",
                "s.session.secret-00112233445566ff.secret",
                "s.session.secret-2.secret",
            ]
        );
        assert_eq!(read(&files, &SESSION), Ok(None));
    }

    /// What the key does not open is reported and stays: another secret's
    /// file, a damaged one, one longer than any that is written here.
    #[test]
    fn a_file_the_key_does_not_open_is_reported_and_stays() {
        let home = tempfile::tempdir().expect("a folder");
        let files = SealedFiles::new(Ok(home.path().to_owned()), Turned);
        let (_, file) = files.file(&SESSION).expect("a folder");
        let mut long = b"session\0".to_vec();
        long.resize(SecretBytes::MAX_LEN + MAX_OVERHEAD + 1, 0);
        for damaged in [b"con\0token".to_vec(), Vec::new(), long] {
            std::fs::write(&file, &damaged).expect("written");
            assert_eq!(read(&files, &SESSION), Err(SecretError::Unreadable));
            assert_eq!(std::fs::read(&file).expect("still there"), damaged);
        }
        assert_eq!(
            now(files.write(&SESSION, &"anew".to_owned().into())),
            Ok(())
        );
        assert_eq!(read(&files, &SESSION), Ok(Some("anew".into())));
    }

    /// A write that fails leaves the secret as it was and nothing beside it.
    #[test]
    fn a_write_that_fails_leaves_nothing_behind() {
        let home = tempfile::tempdir().expect("a folder");
        let files = SealedFiles::new(Ok(home.path().to_owned()), Turned);
        // A folder in the file's place: nothing renames over it.
        std::fs::create_dir_all(home.path().join("s.session.secret/full")).expect("made");
        let written = now(files.write(&SESSION, &"token".to_owned().into()));
        assert!(
            matches!(written, Err(SecretError::Failed(_))),
            "{written:?}"
        );
        assert_eq!(names(home.path()), ["s.session.secret"]);
    }
}
