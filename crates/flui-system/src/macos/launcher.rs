//! The launcher over Launch Services and the Finder: `NSWorkspace`'s
//! `openURL:` for a URI and a document, `activateFileViewerSelectingURLs:`
//! to reveal, and `NSFileManager`'s `trashItemAtURL:` to trash. No command
//! line: nothing reaches `open(1)` or a shell.
//!
//! A URI goes to Launch Services as written, which hands it to the
//! application the user chose for its scheme; the seam admitted only the
//! schemes its caller named. An open first examines the path and opens
//! only a regular file or a folder (`open_for_judging`: a pipe, a device
//! or a socket is refused unopened), without blocking, and judges what the
//! descriptor holds (ADR-0360 §2): its final path (`F_GETPATH`, which names
//! the file every link the open followed led to) must pass the floor
//! (`runs_when_opened`), must not be a program (a file with an execute bit that
//! begins as one, `begins_as_a_program`, or whose
//! name gives it no document's type, `types_as_a_document`), and must not be an
//! application bundle, as Launch Services' `NSURLIsApplicationKey` says;
//! the URL is resolved to a file reference URL while `verify_opened_at_path`
//! confirms `final_path` still names the open descriptor's inode, and that
//! reference URL is handed on before the descriptor closes. A path is handed to Foundation
//! as the file system's bytes, so a name that is not UTF-8 names its file.
//! Every request runs as a work item off the main thread
//! (`apple::queue`, bounded by `off_owner`), since each touches the file system or asks Launch
//! Services, which may wait on a volume; a volume that stops answering
//! holds the request's place until it does.

use std::path::Path;

use flui_platform::launch::{LaunchError, runs_when_opened};

use crate::apple::{ErrorCode, errno, failure};

/// What the file an open opened is, as its descriptor and Launch Services
/// say. Only a regular file or a folder is ever opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OpenedKind {
    /// A regular file; `executable` when any of its execute bits is set and it
    /// begins as a program (`program::begins_as_a_program`) or
    /// does not type as a document ([`types_as_a_document`]), which makes
    /// Launch Services run it in Terminal.
    Regular { executable: bool },
    /// A folder; `application` when Launch Services calls it an
    /// application bundle, which opening launches.
    Folder { application: bool },
}

/// Whether the file an open opened, at `final_path`, may be handed on: a
/// document or a plain folder. A name that runs when opened, an executable
/// and an application bundle are not documents.
pub(super) fn judge(final_path: &Path, kind: OpenedKind) -> Result<(), LaunchError> {
    let runs = runs_when_opened(final_path)
        || matches!(
            kind,
            OpenedKind::Regular { executable: true } | OpenedKind::Folder { application: true }
        );
    if runs {
        Err(LaunchError::NotADocument)
    } else {
        Ok(())
    }
}

/// Whether `identifier`, a file's uniform type, is a document's: a type its
/// name's extension is declared with. A name that says nothing of a file gives
/// it a bare type, a Unix executable's when it has an execute bit, or a type
/// made up for its unknown extension (`dyn.…`).
///
/// An execute bit alone says nothing: exFAT and FAT keep none, and macOS shows
/// every file of such a volume with it.
pub(super) fn types_as_a_document(identifier: Option<&str>) -> bool {
    const UNTYPED: [&str; 4] = [
        "public.data",
        "public.item",
        "public.content",
        "public.unix-executable",
    ];
    identifier
        .is_some_and(|identifier| !identifier.starts_with("dyn.") && !UNTYPED.contains(&identifier))
}

/// The error a file system call on the request's path answered.
pub(super) fn path_error(code: ErrorCode) -> LaunchError {
    match code {
        ErrorCode::Posix(errno::ENOENT | errno::ENOTDIR)
        // NSFileNoSuchFileError, NSFileReadNoSuchFileError.
        | ErrorCode::Cocoa(4 | 260) => LaunchError::NotFound,
        ErrorCode::Posix(errno::EACCES | errno::EPERM)
        // NSFileReadNoPermissionError, NSFileWriteNoPermissionError.
        | ErrorCode::Cocoa(257 | 513) => LaunchError::Denied,
        code => LaunchError::Failed(failure(code)),
    }
}

/// What a file an open opened is, by its type, before Launch Services is
/// asked about a folder.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OpenedType {
    /// A regular file, and whether any execute bit is set.
    Regular { executable: bool },
    /// A folder.
    Folder,
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
impl OpenedType {
    /// What `metadata` says a node is; `None` for anything but a regular
    /// file or a folder: a named pipe, a device, a socket.
    fn of(metadata: &std::fs::Metadata) -> Option<Self> {
        use std::os::unix::fs::PermissionsExt as _;

        if metadata.is_file() {
            Some(Self::Regular {
                executable: metadata.permissions().mode() & 0o111 != 0,
            })
        } else if metadata.is_dir() {
            Some(Self::Folder)
        } else {
            None
        }
    }
}

/// Open the document at `path` to judge it, following its links.
///
/// Only a regular file or a folder is opened: the path is examined first
/// (`stat`), and anything else is refused `NotADocument` unopened, since
/// opening is itself an act on such a node (a named pipe's writer is let
/// through, a tape rewinds, a modem raises its line). The open is then
/// read-only, non-blocking and takes no controlling terminal
/// (`O_NONBLOCK | O_NOCTTY | O_CLOEXEC`), so a node swapped in between the
/// two calls neither holds the work item, and its place, nor becomes this
/// process's terminal; what the descriptor holds is examined again
/// (`fstat`), and one that is no longer the kind the path was is refused
/// the same way. The descriptor is never read.
///
/// Compiled where the crate links libc: on macOS, and for the model's test
/// on Linux.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn open_for_judging(
    path: &Path,
) -> Result<(std::fs::File, OpenedType, std::fs::Metadata), LaunchError> {
    use std::os::unix::fs::OpenOptionsExt as _;

    let io_error = |error: &std::io::Error| path_error(crate::apple::io_code(error));
    let examined = std::fs::metadata(path).map_err(|error| io_error(&error))?;
    let expected = OpenedType::of(&examined).ok_or(LaunchError::NotADocument)?;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY | libc::O_CLOEXEC)
        .open(path)
        .map_err(|error| io_error(&error))?;
    let held = file.metadata().map_err(|error| io_error(&error))?;
    match (expected, OpenedType::of(&held)) {
        (OpenedType::Regular { .. }, Some(opened @ OpenedType::Regular { .. }))
        | (OpenedType::Folder, Some(opened @ OpenedType::Folder)) => Ok((file, opened, held)),
        _ => Err(LaunchError::NotADocument),
    }
}

/// Identity and change-time snapshot of one ancestor directory along a path.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct AncestorStamp {
    dev: u64,
    ino: u64,
    ctime: i64,
    ctime_nsec: i64,
}

/// Snapshot every ancestor directory of `final_path` without following a
/// symlink at any ancestor component.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn snapshot_ancestors(final_path: &Path) -> Result<Vec<AncestorStamp>, LaunchError> {
    use std::os::unix::fs::MetadataExt as _;

    let io_error = |error: &std::io::Error| path_error(crate::apple::io_code(error));
    let mut stamps = Vec::new();
    for ancestor in final_path.ancestors().skip(1) {
        if ancestor.as_os_str().is_empty() {
            continue;
        }
        let meta = std::fs::symlink_metadata(ancestor).map_err(|error| io_error(&error))?;
        if !meta.is_dir() {
            return Err(LaunchError::NotADocument);
        }
        stamps.push(AncestorStamp {
            dev: meta.dev(),
            ino: meta.ino(),
            ctime: meta.ctime(),
            ctime_nsec: meta.ctime_nsec(),
        });
    }
    Ok(stamps)
}

/// Confirm that `final_path` and every ancestor directory along it still name
/// the exact inode and kind `file` opened, untouched by any rename, link swap,
/// parent-directory swap or permission flip while the file reference URL was
/// resolved.
///
/// Compiled where the crate links libc: on macOS, and for the model's test
/// on Linux.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn verify_opened_at_path(
    file: &std::fs::File,
    expected: OpenedType,
    held_before: &std::fs::Metadata,
    ancestors_before: &[AncestorStamp],
    final_path: &Path,
) -> Result<(), LaunchError> {
    use std::os::unix::fs::MetadataExt as _;

    let io_error = |error: &std::io::Error| path_error(crate::apple::io_code(error));
    let at_path = std::fs::symlink_metadata(final_path).map_err(|error| io_error(&error))?;
    let held_after = file.metadata().map_err(|error| io_error(&error))?;
    let ancestors_after = snapshot_ancestors(final_path)?;
    let same_inode = at_path.dev() == held_before.dev()
        && at_path.ino() == held_before.ino()
        && held_after.dev() == held_before.dev()
        && held_after.ino() == held_before.ino();
    let same_kind = OpenedType::of(&held_after) == Some(expected);
    // A regular file's link count and ctime stay fixed unless it was linked,
    // unlinked or chmod'd; a folder's ctime may advance when Finder or a peer
    // creates an entry inside it, while its parent directory's stamp in
    // `ancestors_after` still catches any rename of the folder itself.
    let unchanged_file_links = match expected {
        OpenedType::Regular { .. } => {
            held_after.nlink() == held_before.nlink()
                && held_after.ctime() == held_before.ctime()
                && held_after.ctime_nsec() == held_before.ctime_nsec()
        }
        OpenedType::Folder => true,
    };
    if same_inode && same_kind && unchanged_file_links && ancestors_after == ancestors_before {
        Ok(())
    } else {
        Err(LaunchError::NotADocument)
    }
}

#[cfg(target_os = "macos")]
pub(crate) use appkit::MacLauncher;

#[cfg(target_os = "macos")]
#[expect(
    unsafe_code,
    reason = "the opened file's final path, Foundation's resource keys"
)]
mod appkit {
    use std::os::fd::AsRawFd as _;
    use std::os::unix::ffi::OsStrExt as _;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;

    use flui_platform::capability::Resolver;
    use flui_platform::launch::{
        ExternalUri, LaunchError, LaunchResult, LauncherBackend, LauncherCapability, is_local_path,
    };
    use flui_platform::{Unsupported, UnsupportedReason};
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::{NSArray, NSFileManager, NSNumber, NSString, NSURL};

    use super::{
        OpenedKind, OpenedType, judge, open_for_judging, path_error, snapshot_ancestors,
        types_as_a_document, verify_opened_at_path,
    };
    use crate::apple::ErrorCode;
    use crate::apple::{PATH_MAX, error_code, file_url};
    use crate::off_owner::OffOwner;
    use crate::program::begins_as_a_program;

    /// What a request answers when the runtime has no place for it, or when
    /// Launch Services declined a handler it has.
    fn not_now() -> LaunchError {
        LaunchError::Unsupported(Unsupported::of::<LauncherCapability>(
            UnsupportedReason::Unavailable,
        ))
    }

    /// [`LauncherBackend`] over Launch Services and the Finder.
    pub(crate) struct MacLauncher {
        queue: Rc<OffOwner>,
    }

    impl MacLauncher {
        pub(crate) fn new(queue: Rc<OffOwner>) -> Self {
            Self { queue }
        }
    }

    /// Hand `url` to the application Launch Services picks for it.
    fn hand_on(url: &NSURL) -> LaunchResult {
        let workspace = NSWorkspace::sharedWorkspace();
        if workspace.URLForApplicationToOpenURL(url).is_none() {
            return Err(LaunchError::NoHandler);
        }
        if workspace.openURL(url) {
            Ok(())
        } else {
            Err(not_now())
        }
    }

    /// The path the file `file` holds is at now, every link resolved.
    fn final_path(file: &std::fs::File) -> Result<PathBuf, LaunchError> {
        let mut buffer = [0_u8; PATH_MAX];
        // SAFETY: the descriptor is open for the call, and `F_GETPATH`
        // writes at most `PATH_MAX` bytes, a NUL included, into a buffer of
        // that size that outlives the call.
        let status = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, buffer.as_mut_ptr()) };
        if status == -1 {
            let failed = std::io::Error::last_os_error();
            return Err(path_error(crate::apple::io_code(&failed)));
        }
        let length = buffer
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(buffer.len());
        Ok(PathBuf::from(std::ffi::OsStr::from_bytes(
            &buffer[..length],
        )))
    }

    /// Whether the file at `url` has a document's type.
    #[expect(
        deprecated,
        reason = "its successor, NSURLContentTypeKey, is macOS 11 and a symbol the floor's Foundation lacks"
    )]
    fn is_typed_document(url: &NSURL) -> bool {
        // SAFETY: Foundation's resource key constants live for the process.
        let key = unsafe { objc2_foundation::NSURLTypeIdentifierKey };
        let identifier = url
            .resourceValuesForKeys_error(&NSArray::from_slice(&[key]))
            .ok()
            .and_then(|values| values.objectForKey(key))
            .and_then(|identifier| identifier.downcast::<NSString>().ok())
            .map(|identifier| identifier.to_string());
        types_as_a_document(identifier.as_deref())
    }

    /// Whether `file` begins as a program: a shell script has a document's type, and the
    /// application it opens in may be Terminal, which runs it.
    fn is_a_program(file: &std::fs::File) -> Result<bool, LaunchError> {
        begins_as_a_program(file).map_err(|error| path_error(crate::apple::io_code(&error)))
    }

    /// Whether Launch Services calls the folder at `url` an application.
    fn is_application(url: &NSURL) -> bool {
        // SAFETY: Foundation's resource key constants live for the process.
        let key = unsafe { objc2_foundation::NSURLIsApplicationKey };
        let Ok(values) = url.resourceValuesForKeys_error(&NSArray::from_slice(&[key])) else {
            // A folder whose kind cannot be read is not handed on.
            return true;
        };
        values
            .objectForKey(key)
            .and_then(|value| value.downcast::<NSNumber>().ok())
            .is_some_and(|value| value.boolValue())
    }

    /// Open the document at `path`: open it, pin a file reference URL for the
    /// descriptor's inode while verifying `final_path` still names that inode,
    /// judge what was opened, and hand on the reference URL before closing the
    /// descriptor.
    fn open_document(path: &Path) -> LaunchResult {
        let (file, opened, held_before) = open_for_judging(path)?;
        let resolved_path = final_path(&file)?;
        if !is_local_path(&resolved_path) {
            return Err(LaunchError::NotLocal);
        }
        let ancestors_before = snapshot_ancestors(&resolved_path)?;
        let folder = opened == OpenedType::Folder;
        let path_url = file_url(&resolved_path, folder).ok_or(LaunchError::NotFound)?;
        let url = path_url
            .fileReferenceURL()
            .ok_or(LaunchError::NotADocument)?;
        verify_opened_at_path(
            &file,
            opened,
            &held_before,
            &ancestors_before,
            &resolved_path,
        )?;
        if final_path(&file)? != resolved_path {
            return Err(LaunchError::NotADocument);
        }
        let kind = match opened {
            OpenedType::Regular { executable } => OpenedKind::Regular {
                executable: executable && (!is_typed_document(&url) || is_a_program(&file)?),
            },
            OpenedType::Folder => OpenedKind::Folder {
                application: is_application(&url),
            },
        };
        judge(&resolved_path, kind)?;
        let handed = hand_on(&url);
        drop(file);
        handed
    }

    /// Show `path` selected in the Finder, once it exists.
    fn reveal(path: &Path) -> LaunchResult {
        let metadata = std::fs::symlink_metadata(path)
            .map_err(|error| path_error(crate::apple::io_code(&error)))?;
        let url = file_url(path, metadata.is_dir()).ok_or(LaunchError::NotFound)?;
        NSWorkspace::sharedWorkspace()
            .activateFileViewerSelectingURLs(&NSArray::from_slice(&[&*url]));
        Ok(())
    }

    /// Move `path` to the trash of its volume.
    fn trash(path: &Path) -> LaunchResult {
        let url = file_url(path, false).ok_or(LaunchError::NotFound)?;
        NSFileManager::defaultManager()
            .trashItemAtURL_resultingItemURL_error(&url, None)
            .map_err(|error| match error_code(&error) {
                // NSFeatureUnsupportedError: the volume has no trash.
                ErrorCode::Cocoa(3328) => {
                    LaunchError::Unsupported(Unsupported::of::<LauncherCapability>(
                        UnsupportedReason::NotOnThisDevice,
                    ))
                }
                code => path_error(code),
            })
    }

    impl LauncherBackend for MacLauncher {
        fn open_uri(&self, uri: ExternalUri, answer: Resolver<LaunchResult>) {
            self.queue.dispatch(answer, Err(not_now()), move || {
                let url = NSURL::URLWithString(&NSString::from_str(uri.as_str()))
                    .ok_or(LaunchError::NoHandler)?;
                hand_on(&url)
            });
        }

        fn open_path(&self, path: PathBuf, answer: Resolver<LaunchResult>) {
            self.queue
                .dispatch(answer, Err(not_now()), move || open_document(&path));
        }

        fn reveal_path(&self, path: PathBuf, answer: Resolver<LaunchResult>) {
            self.queue
                .dispatch(answer, Err(not_now()), move || reveal(&path));
        }

        fn trash_path(&self, path: PathBuf, answer: Resolver<LaunchResult>) {
            self.queue
                .dispatch(answer, Err(not_now()), move || trash(&path));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use flui_platform::SystemFailure;
    use flui_platform::launch::LaunchError;

    use super::{OpenedKind, judge, path_error, types_as_a_document};
    use crate::apple::{ErrorCode, errno};

    /// A named pipe a writer waits on, named like a document, is refused
    /// without being opened: an open, even a non-blocking one, would let
    /// the writer through, and a blocking one with no writer would hold its
    /// work item's place forever. A device is refused the same way.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn a_pipe_or_a_device_named_like_a_document_is_refused_without_being_opened() {
        use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
        use std::time::Duration;

        use super::{OpenedType, open_for_judging, snapshot_ancestors, verify_opened_at_path};

        let folder = tempfile::tempdir().expect("a scratch folder");
        let pipe = folder.path().join("report.pdf");
        let made = std::process::Command::new("mkfifo")
            .arg(&pipe)
            .status()
            .expect("mkfifo runs");
        assert!(made.success(), "the pipe was made");

        // A writer's open waits until someone opens the pipe to read.
        let (let_through, writer_opened) = std::sync::mpsc::channel();
        let written = pipe.clone();
        let writer = std::thread::spawn(move || {
            let opened = std::fs::OpenOptions::new().write(true).open(&written);
            let _ = let_through.send(());
            drop(opened);
        });
        // Time for the writer to reach its open; judging before it does
        // would pass whatever the judging opens.
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0634: nothing tells when a thread has reached a blocking open"
        )]
        std::thread::sleep(Duration::from_millis(200));

        let (sent, judged) = std::sync::mpsc::channel();
        let path = pipe.clone();
        std::thread::spawn(move || {
            let _ = sent.send(open_for_judging(&path).map(|(_, opened, _)| opened));
        });
        let judged = judged
            .recv_timeout(Duration::from_secs(5))
            .expect("the pipe was judged without waiting on it");
        assert_eq!(judged, Err(LaunchError::NotADocument));
        assert_eq!(
            writer_opened.recv_timeout(Duration::from_millis(300)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout),
            "judging the pipe opened it: its writer was let through"
        );
        // Let the writer end: a reader that does not wait for it.
        let reader = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&pipe)
            .expect("the pipe opens for a reader");
        writer.join().expect("the writer ended");
        drop(reader);

        assert_eq!(
            open_for_judging(Path::new("/dev/null")).map(|(_, opened, _)| opened),
            Err(LaunchError::NotADocument),
            "a device is no document"
        );
        let sub = folder.path().join("sub");
        std::fs::create_dir_all(&sub).expect("a subfolder");
        let document = sub.join("notes.txt");
        std::fs::write(&document, b"text").expect("a file");
        assert_eq!(
            open_for_judging(&document).map(|(_, opened, _)| opened),
            Ok(OpenedType::Regular { executable: false })
        );
        assert_eq!(
            open_for_judging(folder.path()).map(|(_, opened, _)| opened),
            Ok(OpenedType::Folder)
        );

        let (held, opened, held_before) = open_for_judging(&document).expect("document opens");
        // The folders above are shared with every process, and one that makes a temporary file
        // between the two reads moves a stamp: then both are taken again.
        let ancestors_before =
            flui_testing::eventually("an untouched document", Duration::from_secs(10), || {
                let before = snapshot_ancestors(&document).expect("ancestors");
                verify_opened_at_path(&held, opened, &held_before, &before, &document)
                    .is_ok()
                    .then_some(before)
            });

        // Adding a hard link mutates `nlink`/`ctime` even while `document` still names the inode.
        let hard = folder.path().join("hard.txt");
        std::fs::hard_link(&document, &hard).expect("hard link created");
        assert_eq!(
            verify_opened_at_path(&held, opened, &held_before, &ancestors_before, &document),
            Err(LaunchError::NotADocument)
        );
        std::fs::remove_file(&hard).expect("hard link removed");

        // Flipping an execute bit after opening is caught through `OpenedType::of(&held_after)`.
        let (held, opened, held_before) = open_for_judging(&document).expect("document reopens");
        let ancestors_before = snapshot_ancestors(&document).expect("ancestors");
        std::fs::set_permissions(&document, std::fs::Permissions::from_mode(0o755))
            .expect("chmod +x");
        assert_eq!(
            verify_opened_at_path(&held, opened, &held_before, &ancestors_before, &document),
            Err(LaunchError::NotADocument)
        );
        std::fs::set_permissions(&document, std::fs::Permissions::from_mode(0o644))
            .expect("chmod -x");
        drop(held);

        // Swapping an intermediate parent directory away and back updates the parent ancestor stamp.
        let (held, opened, held_before) = open_for_judging(&document).expect("document reopens");
        let ancestors_before = snapshot_ancestors(&document).expect("ancestors");
        let sub_saved = folder.path().join("sub_saved");
        std::fs::rename(&sub, &sub_saved).expect("sub moved aside");
        std::fs::rename(&sub_saved, &sub).expect("sub moved back");
        assert_eq!(
            verify_opened_at_path(&held, opened, &held_before, &ancestors_before, &document),
            Err(LaunchError::NotADocument)
        );

        // Replacing the leaf with a symlink to the moved document or with another file is caught.
        let ancestors_before = snapshot_ancestors(&document).expect("fresh ancestors");
        let held_before = held.metadata().expect("fresh held metadata");
        let moved = folder.path().join("moved.txt");
        std::fs::rename(&document, &moved).expect("document moved");
        std::os::unix::fs::symlink(&moved, &document).expect("symlink planted");
        assert_eq!(
            verify_opened_at_path(&held, opened, &held_before, &ancestors_before, &document),
            Err(LaunchError::NotADocument)
        );
        std::fs::remove_file(&document).expect("symlink removed");
        std::fs::write(&document, b"other").expect("replacement written");
        assert_eq!(
            verify_opened_at_path(&held, opened, &held_before, &ancestors_before, &document),
            Err(LaunchError::NotADocument)
        );
        drop(held);
    }

    #[test]
    fn only_a_document_or_a_plain_folder_is_handed_on() {
        let cases: [(&str, OpenedKind, Result<(), LaunchError>); 6] = [
            (
                "/Users/a/report.pdf",
                OpenedKind::Regular { executable: false },
                Ok(()),
            ),
            (
                "/Users/a/Projects",
                OpenedKind::Folder { application: false },
                Ok(()),
            ),
            // A link named like a document that led to a script: judged by
            // the final path.
            (
                "/Users/a/run.command",
                OpenedKind::Regular { executable: false },
                Err(LaunchError::NotADocument),
            ),
            (
                "/Users/a/tool",
                OpenedKind::Regular { executable: true },
                Err(LaunchError::NotADocument),
            ),
            (
                "/Applications/Mail.app",
                OpenedKind::Folder { application: true },
                Err(LaunchError::NotADocument),
            ),
            // A bundle Launch Services calls an application under a name
            // the floor does not list.
            (
                "/Users/a/Thing.bundle",
                OpenedKind::Folder { application: true },
                Err(LaunchError::NotADocument),
            ),
        ];
        for (path, kind, expected) in cases {
            assert_eq!(judge(Path::new(path), kind), expected, "{path} {kind:?}");
        }
    }

    #[test]
    fn an_execute_bit_makes_a_program_only_of_a_file_no_name_types() {
        for (identifier, document) in [
            (Some("com.adobe.pdf"), true),
            (Some("public.plain-text"), true),
            (Some("public.unix-executable"), false),
            (Some("public.data"), false),
            (Some("dyn.ah62d4rv4ge81k3u"), false),
            (None, false),
        ] {
            assert_eq!(types_as_a_document(identifier), document, "{identifier:?}");
        }
    }

    #[test]
    fn a_file_system_error_is_named_where_the_contract_names_it() {
        let cases = [
            (ErrorCode::Posix(errno::ENOENT), LaunchError::NotFound),
            (ErrorCode::Posix(errno::ENOTDIR), LaunchError::NotFound),
            (ErrorCode::Cocoa(4), LaunchError::NotFound),
            (ErrorCode::Posix(errno::EACCES), LaunchError::Denied),
            (ErrorCode::Posix(errno::EPERM), LaunchError::Denied),
            (ErrorCode::Cocoa(513), LaunchError::Denied),
            (
                ErrorCode::Posix(5),
                LaunchError::Failed(SystemFailure::Os(5)),
            ),
            (
                ErrorCode::Cocoa(640),
                LaunchError::Failed(SystemFailure::Framework(640)),
            ),
        ];
        for (code, expected) in cases {
            assert_eq!(path_error(code), expected, "{code:?}");
        }
    }
}
