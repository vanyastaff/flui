//! How a client finds an app that `flui run --agent` started: the file the run keeps beside the
//! build output, which says where the app answers and what admits a client to it.
//!
//! The run writes the file and removes it as it ends, so a client reads it anew each time it
//! connects: the run after it answers elsewhere, with another token.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use flui_protocol::launch::{ENDPOINT_ENV, TOKEN_ENV};
use flui_protocol::session::ClientRole;

use crate::{Driver, Endpoint, Error, Interrupt};

/// The file `flui run --agent` keeps in the target directory of the project it runs.
pub const FILE_NAME: &str = "flui-agent.json";

/// How long a client that drives asks again for a seat it was refused. An app hears that a driver
/// left at a later turn of that connection, so the client before this one may still hold it.
const SEAT_WAIT: Duration = Duration::from_millis(500);

/// Why no app was found to connect to.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum FindError {
    /// No session file is above the working directory, and the environment names no app.
    #[error(
        "no running FLUI app found from {from}. Start one with `flui run --agent`, or pass \
         --session <file>, or set {ENDPOINT_ENV} and {TOKEN_ENV}"
    )]
    Nowhere {
        /// The directory the search began in, or why there is none.
        from: String,
    },
    /// The run that kept this session file has ended, or none was there.
    #[error("no app runs for {}: start it with `flui run --agent`", path.display())]
    Missing {
        /// The file that was asked for.
        path: PathBuf,
    },
    /// The session file cannot be read, or is not this user's own.
    #[error("could not read {}: {why}", path.display())]
    Unreadable {
        /// The file.
        path: PathBuf,
        /// What reading it failed with.
        #[source]
        why: io::Error,
    },
    /// The file holds no session.
    #[error("{} is not a flui agent session: {why}", path.display())]
    Malformed {
        /// The file.
        path: PathBuf,
        /// What stands in its place.
        #[source]
        why: serde_json::Error,
    },
    /// The run that forwarded a port to the app has ended, and anyone may have taken the port.
    #[error(
        "the `flui run` that wrote {} (process {pid}) has ended: start it again with \
         `flui run --agent`",
        path.display()
    )]
    RunEnded {
        /// The file it left.
        path: PathBuf,
        /// The process it was.
        pid: u32,
    },
}

/// Where a client reaches an app, and the token that admits it.
#[derive(serde::Serialize, serde::Deserialize, Clone, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "a run writes every field of it, and what a reader does not know is left out there"
)]
pub struct Credentials {
    /// Where the app's agent listens.
    pub endpoint: Endpoint,
    /// At least 32 bytes, hex.
    pub token: String,
    /// The `flui run` process that owns the session; 0 where the environment named the app.
    pub pid: u32,
    /// Where that `flui run` serves `app.reload` and `app.process`, on this host, admitting the
    /// same token (ADR-0401); absent when the run does not rebuild the app on saves
    /// (`--no-hot-reload`, `--release`, an iOS Simulator), and in the credentials the environment
    /// names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credentials")
            .field("endpoint", &self.endpoint)
            .field("token", &"<redacted>")
            .field("pid", &self.pid)
            .field("run", &self.run)
            .finish()
    }
}

impl Credentials {
    /// The credentials a client uses now: those of the session file it was told of, else the ones
    /// in [`ENDPOINT_ENV`] and [`TOKEN_ENV`], else those of the nearest `target/`[`FILE_NAME`]
    /// above the working directory (of [`target_dir_override`], where that is set).
    ///
    /// # Errors
    ///
    /// [`FindError`], as each case says.
    pub fn find(session: Option<&Path>) -> Result<Self, FindError> {
        if let Some(path) = Self::file(session) {
            return Self::read(&path);
        }
        Self::from_env().ok_or_else(|| FindError::Nowhere {
            from: std::env::current_dir()
                .map_or_else(|error| error.to_string(), |cwd| cwd.display().to_string()),
        })
    }

    /// The credentials in [`ENDPOINT_ENV`] and [`TOKEN_ENV`], when both are set and not empty.
    #[must_use]
    pub fn from_env() -> Option<Self> {
        let endpoint = std::env::var(ENDPOINT_ENV).ok().filter(|v| !v.is_empty())?;
        let token = std::env::var(TOKEN_ENV).ok().filter(|v| !v.is_empty())?;
        Some(Self {
            endpoint: Endpoint::Local(endpoint),
            token,
            pid: 0,
            run: None,
        })
    }

    /// The session file [`Self::find`] reads; `None` where the environment names the app, or
    /// nothing does.
    #[must_use]
    pub fn file(session: Option<&Path>) -> Option<PathBuf> {
        if let Some(path) = session {
            return Some(path.to_owned());
        }
        if Self::from_env().is_some() {
            return None;
        }
        let cwd = std::env::current_dir().ok()?;
        find_file(&cwd, target_dir_override().as_deref())
    }

    /// Reads a session file, which must be the current user's own: the search for one goes up from
    /// the working directory, where another user could have left a file that names an endpoint of
    /// theirs.
    ///
    /// Who answers at an [`Endpoint::Local`] is asked as a client connects. A forwarded port names
    /// nobody, and any user may take one that its run let go of, so the session of a run that ended
    /// is refused.
    ///
    /// # Errors
    ///
    /// [`FindError`], as each case says.
    pub fn read(path: &Path) -> Result<Self, FindError> {
        let bytes = read_own(path).map_err(|why| {
            let path = path.to_owned();
            if why.kind() == io::ErrorKind::NotFound {
                FindError::Missing { path }
            } else {
                FindError::Unreadable { path, why }
            }
        })?;
        let credentials: Self =
            serde_json::from_slice(&bytes).map_err(|why| FindError::Malformed {
                path: path.to_owned(),
                why,
            })?;
        #[cfg(unix)]
        if matches!(credentials.endpoint, Endpoint::Forwarded(_)) && !is_running(credentials.pid) {
            return Err(FindError::RunEnded {
                path: path.to_owned(),
                pid: credentials.pid,
            });
        }
        Ok(credentials)
    }

    /// Whether the file at `path` is the session of process `pid`, whoever a mount says owns it.
    #[must_use]
    pub fn is_of(path: &Path, pid: u32) -> bool {
        fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Self>(&bytes).ok())
            .is_some_and(|credentials| credentials.pid == pid)
    }

    /// A driver over the app these reach, once it accepts one within `wait`: in the one seat that
    /// drives it, or beside it for an observer. A seat that is taken is asked for again for half a
    /// second.
    ///
    /// # Errors
    ///
    /// As [`Driver::connect`].
    pub fn connect(&self, role: ClientRole, wait: Duration) -> crate::Result<Driver> {
        self.connect_until(role, wait, &Interrupt::new())
    }

    /// As [`Self::connect`], for as long as `interrupt` is not raised.
    ///
    /// # Errors
    ///
    /// As [`Driver::connect`].
    pub fn connect_until(
        &self,
        role: ClientRole,
        wait: Duration,
        interrupt: &Interrupt,
    ) -> crate::Result<Driver> {
        let mut refused = None;
        loop {
            match Driver::connect(&self.endpoint, &self.token, role, wait, interrupt) {
                Err(Error::NotDriver { .. })
                    if refused.get_or_insert_with(Instant::now).elapsed() < SEAT_WAIT
                        && !interrupt.is_raised() =>
                {
                    #[expect(
                        clippy::disallowed_methods,
                        reason = "ADR-0634: the app tells nobody that a driver has left its seat"
                    )]
                    std::thread::sleep(SEAT_WAIT / 10);
                }
                attached => return attached,
            }
        }
    }
}

/// Where `start` or a directory above it keeps its session file: `target_dir` alone where one is
/// named, else the nearest ancestor's `target/` that holds one.
#[must_use]
pub fn find_file(start: &Path, target_dir: Option<&Path>) -> Option<PathBuf> {
    if let Some(dir) = target_dir {
        let file = dir.join(FILE_NAME);
        return file.is_file().then_some(file);
    }
    start
        .ancestors()
        .map(|dir| dir.join("target").join(FILE_NAME))
        .find(|file| file.is_file())
}

/// The target directory `CARGO_TARGET_DIR` names, which every project builds into and keeps its
/// session file in.
#[must_use]
pub fn target_dir_override() -> Option<PathBuf> {
    std::env::var_os("CARGO_TARGET_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Whether `pid` names a process this user may signal: one of another user has taken the number.
#[cfg(unix)]
fn is_running(pid: u32) -> bool {
    i32::try_from(pid)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
        .is_some_and(|pid| rustix::process::test_kill_process(pid).is_ok())
}

/// The bytes of the file at `path`, refused when another user put it there. On Windows nothing asks
/// who did (`docs/gaps.md`).
#[cfg(windows)]
fn read_own(path: &Path) -> io::Result<Vec<u8>> {
    fs::read(path)
}

#[cfg(unix)]
fn read_own(path: &Path) -> io::Result<Vec<u8>> {
    read_as(path, rustix::process::geteuid().as_raw())
}

/// The bytes of the regular file at `path`, which `user` or the superuser owns, as `sshd` asks of
/// its files. The mode is not asked about: `flui` writes for its user alone, and a mount that keeps
/// no modes (a Windows drive under WSL) answers one for every file, whatever was asked for.
#[cfg(unix)]
fn read_as(path: &Path, user: u32) -> io::Result<Vec<u8>> {
    use std::io::Read as _;
    use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};

    // Asked of the open file, so what is read is what was checked; a pipe put in its place does not
    // hold the open.
    let mut file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(rustix::fs::OFlags::NONBLOCK.bits().cast_signed())
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "it is not a regular file",
        ));
    }
    let owner = metadata.uid();
    if !is_trusted(owner, user) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "it belongs to user {owner}, and this command runs as user {user}; on a mount that \
                 gives every file one owner, build into a directory elsewhere (CARGO_TARGET_DIR)"
            ),
        ));
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Whether the user `current` takes a file of `owner` for its own.
#[cfg(unix)]
const fn is_trusted(owner: u32, current: u32) -> bool {
    owner == current || owner == 0
}

/// Another user's file is asked about through the seam that takes the user: a test cannot become
/// one, nor make a file of one.
#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};

    use super::*;

    #[test]
    fn a_file_another_user_made_is_refused() {
        assert!(is_trusted(1000, 1000), "its own");
        assert!(is_trusted(0, 1000), "the superuser's");
        assert!(!is_trusted(1001, 1000), "another user's");
        assert!(!is_trusted(1000, 0), "a user's, to the superuser");

        let dir = tempfile::tempdir().expect("a directory");
        let file = dir.path().join(FILE_NAME);
        fs::write(&file, "{}").expect("a file");
        // Some mounts answer one mode for every file.
        fs::set_permissions(&file, fs::Permissions::from_mode(0o777)).expect("the file is ours");
        read_own(&file).expect("a mount without modes still holds a session");

        // The superuser owns nothing another user would refuse, so it gives the file away.
        if fs::metadata(&file).expect("the file").uid() == 0 {
            std::os::unix::fs::chown(&file, Some(1001), None).expect("the superuser may");
        }
        let owner = fs::metadata(&file).expect("the file").uid();
        let refused = read_as(&file, owner + 1).expect_err("another user's file");
        assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
        assert!(
            refused
                .to_string()
                .contains(&format!("belongs to user {owner}")),
            "{refused}"
        );
    }
}
