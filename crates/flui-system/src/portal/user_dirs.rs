//! The user's folders as the XDG user directories name them
//! (`$XDG_CONFIG_HOME/user-dirs.dirs`, written by `xdg-user-dirs-update`).
//!
//! No portal names them: the file is read on a blocking pool thread, never on
//! the owner's or the portal's. Inside Flatpak the application's `XDG_CONFIG_HOME` is its
//! own, which a sandbox without access to the host's file leaves to the
//! defaults; the parity source records that run as owed. A folder that is
//! not there for the process (one a Flatpak's manifest does not expose, one
//! the file names and the user never made) answers none.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use flui_platform::capability::Resolver;
use flui_platform::sandbox::UserFolder;
use flui_platform::{SystemFailure, Unsupported, UnsupportedReason};

use super::Portal;
use crate::user_dirs::{UserDir, UserDirBackend, UserDirError, UserDirResult};

/// The largest `user-dirs.dirs` read, in bytes: the file names nine
/// folders; one larger is not that file.
const MAX_FILE_LEN: u64 = 64 * 1024;

/// [`UserDirBackend`] over the XDG user directories.
pub(crate) struct XdgUserDirs {
    portal: Rc<Portal>,
}

impl XdgUserDirs {
    pub(crate) fn new(portal: Rc<Portal>) -> Self {
        Self { portal }
    }
}

impl UserDirBackend for XdgUserDirs {
    fn locate(&self, dir: UserDir, answer: Resolver<UserDirResult>) {
        let Ok(reservation) = self.portal.reserve() else {
            let _ = answer.resolve(Err(Unsupported::new(UnsupportedReason::Unavailable).into()));
            return;
        };
        self.portal
            .spawn_reserved(reservation, move |_| async move {
                let located = zruntime::unblock(move || {
                    locate(dir, &Environment::of_process())
                        .map(|folder| folder.filter(|folder| is_there(folder)))
                })
                .await;
                let _ = answer.resolve(located);
            });
    }
}

/// The folder a Flatpak manifest's `xdg-<name>` entry names, as the user's
/// `user-dirs.dirs` places it; `None` for a folder the file does not
/// configure, which Flatpak ignores too. Reads the file system: off the
/// owner thread only.
pub(super) fn named_folder(folder: UserFolder) -> Option<PathBuf> {
    let dir = match folder {
        UserFolder::Desktop => UserDir::Desktop,
        UserFolder::Documents => UserDir::Documents,
        UserFolder::Download => UserDir::Downloads,
        UserFolder::Music => UserDir::Music,
        UserFolder::Pictures => UserDir::Pictures,
        UserFolder::PublicShare => UserDir::PublicShare,
        UserFolder::Videos => UserDir::Videos,
        UserFolder::Templates => UserDir::Templates,
        _ => return None,
    };
    locate(dir, &Environment::of_process()).ok().flatten()
}

/// Whether `folder` is a folder the process reaches. A Flatpak sees the
/// user's folders only as its manifest's `filesystems` expose them, which
/// the sandbox shows by mounting them and nothing else tells: a folder it
/// is not given is not there, and the layer names no folder the process
/// cannot open. Outside a sandbox the same holds for a folder the user's
/// file names but never made.
fn is_there(folder: &Path) -> bool {
    std::fs::metadata(folder).is_ok_and(|metadata| metadata.is_dir())
}

/// What the lookup reads from the process: its home and its configuration
/// folder.
struct Environment {
    home: Option<PathBuf>,
    config_home: Option<PathBuf>,
}

impl Environment {
    fn of_process() -> Self {
        Self {
            home: std::env::var_os("HOME").map(PathBuf::from),
            config_home: std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from),
        }
    }
}

/// The folder of `dir` in `environment`.
fn locate(dir: UserDir, environment: &Environment) -> UserDirResult {
    let home = environment
        .home
        .clone()
        .filter(|home| home.is_absolute())
        .ok_or(UserDirError::Unsupported(Unsupported::new(
            UnsupportedReason::Unavailable,
        )))?;
    let Some(key) = key(dir) else {
        return Ok(Some(home));
    };
    // A relative `XDG_CONFIG_HOME` is ignored, as the base directory
    // specification says.
    let config = environment
        .config_home
        .clone()
        .filter(|config| config.is_absolute())
        .unwrap_or_else(|| home.join(".config"));
    let named = match read_bounded(&config.join("user-dirs.dirs")) {
        Ok(Some(bytes)) => named(&bytes, key, &home),
        Ok(None) => None,
        Err(failure) => return Err(failure.into()),
    };
    Ok(match named {
        // Pointed at the home folder: the user switched it off.
        Some(folder) if folder == home => None,
        Some(folder) => Some(folder),
        // Unnamed: the desktop is `~/Desktop`, as GLib and Qt answer; the
        // rest have no folder.
        None if dir == UserDir::Desktop => Some(home.join("Desktop")),
        None => None,
    })
}

/// The file's key for `dir`; `None` for the home folder, which no key names.
fn key(dir: UserDir) -> Option<&'static str> {
    Some(match dir {
        UserDir::Home => return None,
        UserDir::Desktop => "XDG_DESKTOP_DIR",
        UserDir::Documents => "XDG_DOCUMENTS_DIR",
        UserDir::Downloads => "XDG_DOWNLOAD_DIR",
        UserDir::Music => "XDG_MUSIC_DIR",
        UserDir::Pictures => "XDG_PICTURES_DIR",
        UserDir::Videos => "XDG_VIDEOS_DIR",
        UserDir::Templates => "XDG_TEMPLATES_DIR",
        UserDir::PublicShare => "XDG_PUBLICSHARE_DIR",
    })
}

/// The bytes of the regular file at `path`, `None` when it does not exist; at
/// most [`MAX_FILE_LEN`] bytes, a non-regular node or a larger file failing as
/// malformed without blocking on a FIFO or device.
fn read_bounded(path: &Path) -> Result<Option<Vec<u8>>, SystemFailure> {
    use std::os::unix::fs::OpenOptionsExt as _;

    let examined = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(SystemFailure::Os(error.raw_os_error().unwrap_or(libc::EIO))),
    };
    if !examined.is_file() || examined.len() > MAX_FILE_LEN {
        return Err(SystemFailure::MalformedAnswer);
    }
    let file = match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(SystemFailure::Os(error.raw_os_error().unwrap_or(libc::EIO))),
    };
    let held = file
        .metadata()
        .map_err(|error| SystemFailure::Os(error.raw_os_error().unwrap_or(libc::EIO)))?;
    if !held.is_file() || held.len() > MAX_FILE_LEN {
        return Err(SystemFailure::MalformedAnswer);
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE_LEN + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| SystemFailure::Os(error.raw_os_error().unwrap_or(libc::EIO)))?;
    if u64::try_from(bytes.len()).is_ok_and(|len| len > MAX_FILE_LEN) {
        return Err(SystemFailure::MalformedAnswer);
    }
    Ok(Some(bytes))
}

/// The folder `bytes` names under `key`: the last assignment `KEY=…` in the
/// file, when its value is UTF-8 `"value"` naming `$HOME`, `$HOME/…` or a
/// plain absolute path, with `\` escaping the next character, as
/// `xdg-user-dirs` writes and GLib reads it. When that last assignment is not
/// UTF-8, lacks closing quotes, climbs, resets the root or takes any other
/// form, it names nothing rather than falling back to an earlier superseded
/// line.
fn named(bytes: &[u8], key: &str, home: &Path) -> Option<PathBuf> {
    let rest = bytes.split(|&byte| byte == b'\n').rev().find_map(|line| {
        let line = line.strip_suffix(b"\r").unwrap_or(line).trim_ascii_start();
        let rest = line.strip_prefix(key.as_bytes())?.trim_ascii_start();
        Some(rest.strip_prefix(b"=")?.trim_ascii_start())
    })?;
    let raw = rest.strip_prefix(b"\"")?;
    let mut escaped = false;
    let mut end = None;
    for (index, &byte) in raw.iter().enumerate() {
        if escaped {
            escaped = false;
        } else if byte == b'\\' {
            escaped = true;
        } else if byte == b'"' {
            end = Some(index);
            break;
        }
    }
    let quoted = std::str::from_utf8(&raw[..end?]).ok()?;
    let mut value = String::with_capacity(quoted.len());
    let mut escaping = false;
    for character in quoted.chars() {
        if escaping {
            value.push(character);
            escaping = false;
        } else if character == '\\' {
            escaping = true;
        } else {
            value.push(character);
        }
    }
    if escaping {
        return None;
    }
    folder(&value, home)
}

/// The folder a value names: relative to `home` after `$HOME`, or a plain
/// absolute path.
fn folder(value: &str, home: &Path) -> Option<PathBuf> {
    if let Some(relative) = value.strip_prefix("$HOME") {
        return match relative.strip_prefix('/') {
            Some(relative) => flui_platform::sandbox::join_subpath(home, relative),
            None if relative.is_empty() => Some(home.to_path_buf()),
            None => None,
        };
    }
    let path = Path::new(value);
    (value.starts_with('/') && flui_platform::sandbox::is_plain(path)).then(|| path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{Environment, is_there, locate, named};
    use crate::user_dirs::UserDir;

    #[test]
    fn a_line_names_its_folder_under_home_or_absolute() {
        let home = Path::new("/home/ann");
        let mut text = b"# written by xdg-user-dirs-update \xff\n\
                    XDG_DOWNLOAD_DIR=\"$HOME/Downloads\"\n\
                    XDG_MUSIC_DIR=\"/mnt/music\"\n\
                    XDG_VIDEOS_DIR=\"$HOME/My \\\"Videos\\\"\"\n\
                    XDG_DOWNLOAD_DIR=\"$HOME/Incoming\"\n\
                    XDG_TEMPLATES_DIR=\"relative\"\n\
                    XDG_PICTURES_DIR=\"$HOME/Pictures\"\n\
                    XDG_PICTURES_DIR=\"$HOME/../etc\"\n\
                    XDG_DOCUMENTS_DIR=\"$HOME//etc\"\n\
                    XDG_PUBLICSHARE_DIR=\"$HOME/Public/.\"\n\
                    XDG_DESKTOP_DIR=\"/mnt/Desktop/.\"\n\
                    XDG_ROOT_CLIMB=\"/mnt/../etc\"\n"
            .to_vec();
        text.extend_from_slice(b"XDG_INVALID_UTF8=\"$HOME/M\xffsic\"\n");
        let cases: [(&str, Option<&str>); 10] = [
            // The last line of a key wins; an invalid override clears rather than resurrecting.
            ("XDG_DOWNLOAD_DIR", Some("/home/ann/Incoming")),
            ("XDG_MUSIC_DIR", Some("/mnt/music")),
            ("XDG_VIDEOS_DIR", Some("/home/ann/My \"Videos\"")),
            ("XDG_TEMPLATES_DIR", None),
            ("XDG_PICTURES_DIR", None),
            ("XDG_DOCUMENTS_DIR", None),
            ("XDG_PUBLICSHARE_DIR", None),
            ("XDG_DESKTOP_DIR", None),
            ("XDG_ROOT_CLIMB", None),
            ("XDG_INVALID_UTF8", None),
        ];
        for (key, folder) in cases {
            assert_eq!(named(&text, key, home), folder.map(PathBuf::from), "{key}");
        }
    }

    #[test]
    fn a_fifo_user_dirs_file_is_refused_without_opening() {
        use std::os::unix::fs::OpenOptionsExt as _;
        use std::sync::{Arc, Barrier};
        use std::time::Duration;

        use flui_platform::SystemFailure;

        use crate::user_dirs::UserDirError;

        struct FifoWriterGuard {
            fifo: PathBuf,
            writer: Option<std::thread::JoinHandle<()>>,
        }

        impl Drop for FifoWriterGuard {
            fn drop(&mut self) {
                let reader = std::fs::OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_NONBLOCK)
                    .open(&self.fifo);
                if let Some(writer) = self.writer.take() {
                    let _ = writer.join();
                }
                drop(reader);
            }
        }

        let directory = tempfile::tempdir().expect("a scratch folder");
        let fifo = directory.path().join("user-dirs.dirs");
        let status = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .expect("mkfifo runs");
        assert!(status.success(), "the pipe was made");

        let ready = Arc::new(Barrier::new(2));
        let writer_ready = Arc::clone(&ready);
        let (let_through, writer_opened) = std::sync::mpsc::channel();
        let written = fifo.clone();
        let writer = std::thread::spawn(move || {
            writer_ready.wait();
            let opened = std::fs::OpenOptions::new().write(true).open(&written);
            let _ = let_through.send(());
            drop(opened);
        });
        let _guard = FifoWriterGuard {
            fifo,
            writer: Some(writer),
        };
        ready.wait();
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0634: nothing tells when a thread has reached a blocking open"
        )]
        std::thread::sleep(Duration::from_millis(100));

        let environment = Environment {
            home: Some(PathBuf::from("/home/ann")),
            config_home: Some(directory.path().to_path_buf()),
        };
        assert_eq!(
            locate(UserDir::Music, &environment),
            Err(UserDirError::Failed(SystemFailure::MalformedAnswer))
        );
        assert_eq!(
            writer_opened.recv_timeout(Duration::from_millis(200)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout),
            "reading user-dirs.dirs must not open a FIFO"
        );
    }

    #[test]
    fn a_folder_pointed_at_home_is_switched_off_and_an_unnamed_desktop_is_the_default() {
        let directory = std::env::temp_dir().join(format!("flui-user-dirs-{}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("a scratch folder");
        std::fs::write(
            directory.join("user-dirs.dirs"),
            "XDG_DOCUMENTS_DIR=\"$HOME/\"\nXDG_MUSIC_DIR=\"$HOME/Music\"\n",
        )
        .expect("the file is written");
        let environment = Environment {
            home: Some(PathBuf::from("/home/ann")),
            config_home: Some(directory.clone()),
        };
        assert_eq!(locate(UserDir::Documents, &environment), Ok(None));
        assert_eq!(
            locate(UserDir::Music, &environment),
            Ok(Some(PathBuf::from("/home/ann/Music")))
        );
        assert_eq!(
            locate(UserDir::Desktop, &environment),
            Ok(Some(PathBuf::from("/home/ann/Desktop")))
        );
        assert_eq!(locate(UserDir::Videos, &environment), Ok(None));
        assert_eq!(
            locate(UserDir::Home, &environment),
            Ok(Some(PathBuf::from("/home/ann")))
        );
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn a_folder_the_process_does_not_reach_is_not_there() {
        let directory = tempfile::tempdir().expect("a scratch folder");
        let file = directory.path().join("a file");
        std::fs::write(&file, b"").expect("the file is written");
        assert!(is_there(directory.path()));
        assert!(!is_there(&file), "a file is no folder");
        assert!(
            !is_there(&directory.path().join("Documents")),
            "a folder a sandbox does not mount, or nobody made"
        );
    }
}
