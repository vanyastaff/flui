//! The endpoints this command serves itself, private to the current user: the relay that
//! carries a page's agent ([`super::browser::relay`]) and `flui run`'s run endpoint
//! (`run.reload`, ADR-0401). Both poll their clients through [`PolledStream`], which reads and
//! writes a Windows named pipe as a Unix socket reads and writes.

use std::io;

use flui_protocol::endpoint::PolledStream;
use interprocess::local_socket::traits::Stream as _;
use interprocess::local_socket::{Listener, ListenerNonblockingMode, ListenerOptions, Stream};

use super::client::name;

/// `stream`, a client of an endpoint this command serves or a test's client of one, polled.
///
/// # Errors
///
/// The stream could not be put in non-blocking mode.
pub(crate) fn polled(stream: Stream) -> io::Result<PolledStream<Stream>> {
    stream.set_nonblocking(true)?;
    Ok(PolledStream::new(stream))
}

/// The session's endpoint, private to the current user: a socket in the session's `0700`
/// directory, or a pipe whose DACL grants the current user alone.
#[cfg(unix)]
pub(crate) fn bind(endpoint: &str) -> io::Result<Listener> {
    use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _};
    use std::path::Path;

    use interprocess::local_socket::traits::Listener as _;

    let path = Path::new(endpoint);
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let owner = rustix::process::geteuid().as_raw();
    let refused = || {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the socket's directory must be a real 0700 directory owned by the current user",
        )
    };
    let before = std::fs::symlink_metadata(parent)?;
    if !before.is_dir() || before.uid() != owner || before.mode() & 0o077 != 0 {
        return Err(refused());
    }
    let mut listener = ListenerOptions::new()
        .name(name(endpoint)?)
        .nonblocking(ListenerNonblockingMode::Both)
        .create_sync()?;
    let Ok(after) = std::fs::symlink_metadata(parent) else {
        listener.do_not_reclaim_name_on_drop();
        return Err(refused());
    };
    if !after.is_dir() || after.dev() != before.dev() || after.ino() != before.ino() {
        listener.do_not_reclaim_name_on_drop();
        return Err(refused());
    }
    let socket = std::fs::symlink_metadata(path)?;
    if after.uid() != owner
        || after.mode() & 0o077 != 0
        || !socket.file_type().is_socket()
        || socket.uid() != owner
    {
        drop(listener);
        return Err(refused());
    }
    Ok(listener)
}

#[cfg(windows)]
pub(crate) fn bind(endpoint: &str) -> io::Result<Listener> {
    use interprocess::os::windows::local_socket::ListenerOptionsExt as _;

    let descriptor = current_user_security_descriptor()?;
    ListenerOptions::new()
        .name(name(endpoint)?)
        .nonblocking(ListenerNonblockingMode::Both)
        .security_descriptor(descriptor)
        .create_sync()
}

/// A Windows security descriptor with a protected DACL granting the current user all access and
/// nobody else any.
#[cfg(windows)]
pub(super) fn current_user_security_descriptor()
-> io::Result<interprocess::os::windows::security_descriptor::SecurityDescriptor> {
    use interprocess::os::windows::security_descriptor::SecurityDescriptor;

    let sddl = widestring::U16CString::from_str(format!("D:P(A;;GA;;;{})", current_user_sid()?))
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    SecurityDescriptor::deserialize(&sddl)
}

/// The current user's SID in string form (`S-1-5-21-…`), read from the process token rather than
/// an external command. The user is named by SID rather than as the object's owner, which is the
/// Administrators group for an elevated process.
#[cfg(windows)]
pub(super) fn current_user_sid() -> io::Result<String> {
    use std::sync::OnceLock;
    use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use windows::core::PWSTR;

    struct HandleGuard(HANDLE);
    impl Drop for HandleGuard {
        fn drop(&mut self) {
            #[expect(unsafe_code, reason = "closes the owned process-token HANDLE on drop")]
            // SAFETY: `self.0` was opened by `OpenProcessToken` and is closed once here.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }

    struct LocalGuard(*mut std::ffi::c_void);
    impl Drop for LocalGuard {
        fn drop(&mut self) {
            #[expect(unsafe_code, reason = "frees the LocalAlloc'd SID string on drop")]
            // SAFETY: `self.0` was allocated by `ConvertSidToStringSidW` and is freed once here.
            let _: HLOCAL = unsafe { LocalFree(Some(HLOCAL(self.0))) };
        }
    }

    static SID: OnceLock<String> = OnceLock::new();
    if let Some(sid) = SID.get() {
        return Ok(sid.clone());
    }
    let mut token = HANDLE::default();
    #[expect(
        unsafe_code,
        reason = "reads the current process token via Win32 FFI to extract the user SID"
    )]
    // SAFETY: `GetCurrentProcess` returns a valid pseudo-handle and `token` is a live out-pointer.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) }
        .map_err(io::Error::from)?;
    let token = HandleGuard(token);

    let mut len = 0_u32;
    #[expect(unsafe_code, reason = "queries the required byte length for TokenUser")]
    // SAFETY: size query with `None` buffer and live `len` out-pointer.
    let _: windows::core::Result<()> =
        unsafe { GetTokenInformation(token.0, TokenUser, None, 0, &raw mut len) };
    if len == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut buffer = vec![0_u64; (len as usize).div_ceil(8)];
    #[expect(unsafe_code, reason = "reads TokenUser into an 8-byte-aligned buffer")]
    // SAFETY: `buffer` is 8-byte aligned and holds at least `len` writable bytes.
    unsafe {
        GetTokenInformation(
            token.0,
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            len,
            &raw mut len,
        )
    }
    .map_err(io::Error::from)?;

    let mut text = PWSTR::null();
    #[expect(
        unsafe_code,
        reason = "formats the TokenUser SID into an SDDL SID string"
    )]
    // SAFETY: `buffer` holds a valid `TOKEN_USER` whose `User.Sid` lives for the call; on success
    // `text` owns a `LocalAlloc`'d NUL-terminated UTF-16 string freed by `LocalGuard`.
    let sid = unsafe {
        let user = &*buffer.as_ptr().cast::<TOKEN_USER>();
        ConvertSidToStringSidW(user.User.Sid, &raw mut text).map_err(io::Error::from)?;
        let _guard = LocalGuard(text.0.cast());
        text.to_string()
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?
    };
    let _ = SID.set(sid.clone());
    Ok(sid)
}

#[cfg(test)]
mod tests {
    use std::io::{self, Read as _, Write as _};
    use std::time::Duration;

    use flui_protocol::endpoint::{PIPE_WRITE_CHUNK, PolledStream};
    use interprocess::local_socket::traits::{Listener as _, Stream as _};
    use interprocess::local_socket::{Listener, Stream};

    use super::{bind, polled};
    use crate::agent::client::name;
    use crate::testing::until_ready;

    /// How long a test waits for the other end.
    const WAIT: Duration = Duration::from_secs(10);

    /// A private endpoint, its listener, and one client connected to it with the server's end
    /// accepted.
    fn connected() -> (tempfile::TempDir, Listener, Stream, PolledStream<Stream>) {
        let (dir, address) = crate::agent::private_endpoint("polled").expect("an endpoint");
        let listener = bind(&address).expect("bind");
        let client = Stream::connect(name(&address).expect("a name")).expect("connect");
        let served = until_ready(WAIT, "accepted client", || listener.accept()).expect("accept");
        (dir, listener, client, polled(served).expect("non-blocking"))
    }

    /// A connection the peer keeps open but sends nothing on reads as waiting, what the peer
    /// sends reads as itself, and the peer gone reads as the end. Fails on Windows if an empty
    /// read of an open pipe is taken for its end.
    #[test]
    fn a_quiet_connection_waits_and_a_closed_one_ends() {
        let (_dir, _listener, client, served) = connected();
        let mut chunk = [0_u8; 64];
        let read = (&served).read(&mut chunk).map_err(|error| error.kind());
        assert_eq!(read, Err(io::ErrorKind::WouldBlock), "nothing has come yet");

        (&client).write_all(b"hello\n").expect("the client writes");
        let read = until_ready(WAIT, "line", || (&served).read(&mut chunk)).expect("a read");
        assert_eq!(&chunk[..read], b"hello\n");

        drop(client);
        let end = until_ready(WAIT, "end", || (&served).read(&mut chunk));
        assert_eq!(
            end.map_err(|error| error.kind()),
            Ok(0),
            "the end reads as the end"
        );
    }

    /// A reply many times the pipe's buffer reaches a client that polls instead of blocking in
    /// a read, and starts reading only after the write found no room. Fails on Windows if a
    /// write offers more than the pipe takes whole, which never moves while the client polls,
    /// or hands on a write that took nothing.
    #[test]
    fn a_reply_larger_than_the_buffer_reaches_a_client_that_polls() {
        let (_dir, _listener, client, served) = connected();
        let client = polled(client).expect("non-blocking");
        // Past what any host buffers for an unread socket or pipe.
        let reply = (0..8192 * PIPE_WRITE_CHUNK)
            .map(|i| u8::try_from(i % 251).expect("BUG: below 251"))
            .collect::<Vec<u8>>();

        // Nobody reads yet: the writes fill the buffer until one finds no room.
        let mut written = 0;
        loop {
            match (&served).write(&reply[written..]) {
                Ok(0) => panic!("a write took nothing and said so"),
                Ok(count) => written += count,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) => panic!("the write failed: {error}"),
            }
            assert!(written < reply.len(), "the whole reply fit an unread pipe");
        }

        // Then the client polls a little at a time, and each turn offers the rest again.
        let mut read = Vec::with_capacity(reply.len());
        let mut chunk = [0_u8; 1024];
        while read.len() < reply.len() {
            if written < reply.len() {
                match (&served).write(&reply[written..]) {
                    Ok(0) => panic!("a write took nothing and said so"),
                    Ok(count) => written += count,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                    Err(error) => panic!("the write failed: {error}"),
                }
            }
            let count = until_ready(WAIT, "reply bytes", || (&client).read(&mut chunk))
                .expect("the client reads");
            assert!(count > 0, "the reply ended after {} bytes", read.len());
            read.extend_from_slice(&chunk[..count]);
        }
        assert_eq!(read, reply, "the client reads the reply whole and in order");
    }

    #[cfg(unix)]
    #[test]
    fn bind_refuses_a_shared_or_symlinked_directory_without_creating_the_socket() {
        use std::os::unix::fs::PermissionsExt as _;

        let shared = tempfile::tempdir().expect("shared dir");
        let shared_sock = shared.path().join("run.sock");
        std::fs::write(&shared_sock, b"sentinel").expect("sentinel");
        std::fs::set_permissions(shared.path(), std::fs::Permissions::from_mode(0o755))
            .expect("mode set");
        let err = bind(shared_sock.to_str().expect("utf-8")).expect_err("0755 refused");
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(
            std::fs::read(&shared_sock).expect("sentinel untouched"),
            b"sentinel"
        );

        let private = tempfile::tempdir().expect("private dir");
        std::fs::set_permissions(private.path(), std::fs::Permissions::from_mode(0o700))
            .expect("mode set");
        let target_sentinel = private.path().join("run.sock");
        std::fs::write(&target_sentinel, b"sentinel").expect("sentinel");
        let outer = tempfile::tempdir().expect("outer dir");
        let link = outer.path().join("linked");
        std::os::unix::fs::symlink(private.path(), &link).expect("symlink");
        let linked_sock = link.join("run.sock");
        let err = bind(linked_sock.to_str().expect("utf-8")).expect_err("symlink refused");
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(
            std::fs::read(&target_sentinel).expect("sentinel untouched"),
            b"sentinel"
        );
    }
}
