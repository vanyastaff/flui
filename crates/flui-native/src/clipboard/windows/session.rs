//! The Win32 clipboard while the clipboard thread holds it open: what a request
//! reads, writes and clears.
//!
//! What another process put there is untrusted: its memory is read within its
//! own size, and measured against the caller's limit before anything is
//! copied out of it.
//!
//! An expiring write that lands is recorded with the clipboard's sequence
//! number and owner, read once its session closed (closing a session that
//! changed the clipboard moves the number again), and only while the thread's
//! window still owns it (ADR-0363). A conditional clear opens the clipboard,
//! which shuts every other process out until it closes, and empties it only
//! while the owner is still the thread's window and the sequence number is
//! still the recorded one: the check and the clear are one step, so a copy
//! another process makes can land only before the check, which then sees it,
//! or after the clear.

use std::marker::PhantomData;
use std::mem::ManuallyDrop;
use std::ptr::NonNull;
use std::sync::Arc;

use flui_platform::{
    ClipboardAsk, ClipboardEntryId, ClipboardError, ClipboardFormat, ClipboardPayloadRead,
    ClipboardRead, ClipboardWrite, ClipboardWritten,
    transfer::{Mime, TransferLimits, TransferPayload},
};
use windows::Win32::{
    Foundation::{ERROR_TIMEOUT, GlobalFree, HANDLE, HGLOBAL, HWND},
    System::{
        DataExchange::{
            CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardOwner,
            GetClipboardSequenceNumber, IsClipboardFormatAvailable, OpenClipboard,
            RegisterClipboardFormatW, SetClipboardData,
        },
        Memory::{GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
        Ole::{CF_HDROP, CF_UNICODETEXT},
    },
};

use crate::clipboard::cf_html;
use crate::clipboard::lane::{PayloadRead, ServedClipboard};
use crate::drag::file_drop;
use crate::host::{
    ClearDecision, ExpiredClear, ExpiredEntry, ExpiringRecord, admit_payload_bytes, admit_text,
    host_text,
};

/// `CF_UNICODETEXT`: UTF-16 with a NUL after it.
const TEXT: u32 = CF_UNICODETEXT.0 as u32;

/// `CF_HDROP`: the paths of files behind a header.
const FILES: u32 = CF_HDROP.0 as u32;

/// The clipboard, open on the clipboard thread with the owner window. The
/// only way this module opens it, and only the clipboard thread does, so no
/// two of FLUI's sessions ever overlap.
///
/// Anyone else is shut out by Win32 itself: the session opens with the owner
/// window, and Win32 refuses a concurrent `OpenClipboard` from any other
/// owner, `NULL` included. Dropping the session closes the clipboard.
struct ClipboardSession {
    /// The window the clipboard is open with, which an `EmptyClipboard`
    /// makes its owner.
    owner: HWND,
    /// A session is the clipboard thread's: Win32 ties an open clipboard
    /// to the thread that opened it.
    _thread: PhantomData<*const ()>,
}

/// The open clipboard at one request's turn, with the thread's record of the
/// last expiring entry that landed.
pub(super) struct ClipboardTurn<'thread> {
    session: ClipboardSession,
    expiring: &'thread mut ExpiringRecord<Stamp>,
    /// The write that landed in this session, stamped once it is closed.
    committed_write: Option<CommittedWrite>,
}

impl<'thread> ClipboardTurn<'thread> {
    /// Open the clipboard with `owner`; `None` if another window holds it open.
    pub(super) fn try_new(
        owner: HWND,
        expiring: &'thread mut ExpiringRecord<Stamp>,
    ) -> Option<Self> {
        let session = ClipboardSession::try_open(owner)?;
        Some(Self {
            session,
            expiring,
            committed_write: None,
        })
    }

    /// Close the clipboard, then stamp a write that landed: closing it moves
    /// the sequence number once more.
    pub(super) fn close(self) {
        let owner = self.session.owner;
        drop(self.session);
        if let Some(committed_write) = self.committed_write {
            committed_write.stamp(owner, self.expiring);
        }
    }
}

impl ClipboardTurn<'_> {
    fn payload(&mut self, ask: &ClipboardAsk) -> ClipboardPayloadRead {
        for format in ask.formats() {
            let found = match format {
                ClipboardFormat::Text => self
                    .session
                    .text(|bytes| admit_bytes(bytes, ask.limits()))?
                    .map(TransferPayload::Text),
                ClipboardFormat::Html => self.session.html(ask.limits())?,
                ClipboardFormat::Media(mime) => self.session.media(mime, ask.limits())?,
                _ => None,
            };
            if found.is_some() {
                return Ok(found);
            }
        }
        Ok(None)
    }
}

impl ServedClipboard for ClipboardTurn<'_> {
    fn read_text(&mut self) -> ClipboardRead {
        let text = self.session.text(admit_text)?;
        text.map_or(Ok(None), host_text)
    }

    /// The first format in `ask` that the clipboard holds, measured against
    /// `ask.limits()` before it is copied (ADR-0312 §7).
    fn read(&mut self, ask: &ClipboardAsk) -> PayloadRead {
        self.payload(ask).into()
    }

    fn write(&mut self, write: ClipboardWrite) -> ClipboardWritten {
        let entry = write.entry();
        self.session.write(write)?;
        // A write that failed before `EmptyClipboard` left the clipboard as it
        // was; one that failed after moved the sequence number, which the
        // recorded entry then misses.
        self.committed_write = Some(CommittedWrite(entry));
        Ok(())
    }

    fn clear_expired(&mut self, entry: ExpiredEntry) -> ExpiredClear {
        self.session.clear_expired(entry, self.expiring)
    }
}

/// What Win32 says of the clipboard's entry: its sequence number, which
/// every change, every emptying and the close of a session that changed it
/// moves, and whether the thread's window owns it. Two stamps are equal only
/// while no other write landed between them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Stamp {
    sequence: u32,
    owned: bool,
}

impl Stamp {
    /// The clipboard's stamp now, for the thread's window `owner`. With no
    /// session open another process may change the clipboard between the two
    /// reads: the owner is read first, so a change after it moves the
    /// sequence number past what any later stamp, which that process's
    /// ownership marks as not the window's, can equal.
    fn read(owner: HWND) -> Self {
        // SAFETY: a plain FFI call with no arguments. It failing means the
        // clipboard has no owner, which is not the thread's window.
        let current = unsafe { GetClipboardOwner() };
        // SAFETY: a plain FFI call with no arguments, which reads the window
        // station's counter.
        let sequence = unsafe { GetClipboardSequenceNumber() };
        Self {
            sequence,
            owned: current.is_ok_and(|current| current == owner),
        }
    }
}

/// A write that landed and the entry it makes when it expires, stamped once
/// its session closed.
struct CommittedWrite(Option<ClipboardEntryId>);

impl CommittedWrite {
    /// Record the write's entry in `expiring` with the clipboard's stamp
    /// after the close. A clipboard the window no longer owns lost the entry
    /// to another process already, and nothing is recorded.
    fn stamp(self, owner: HWND, expiring: &mut ExpiringRecord<Stamp>) {
        let stamp = Stamp::read(owner);
        expiring.landed(self.0.filter(|_| stamp.owned), stamp);
    }
}

impl ClipboardSession {
    /// Opens the clipboard with `owner`; `None` if another window holds it
    /// open.
    fn try_open(owner: HWND) -> Option<Self> {
        // SAFETY: plain FFI call; `owner` is the owner window, which is never
        // destroyed. The result is checked, and the session is only
        // constructed on success.
        unsafe { OpenClipboard(Some(owner)) }.ok()?;
        Some(Self {
            owner,
            _thread: PhantomData,
        })
    }

    /// Empty the clipboard if it still holds the expiring entry `entry`
    /// names, as `expiring` recorded it: the stamp is read and the clipboard
    /// emptied in this one session, which no other process can change.
    fn clear_expired(
        &self,
        entry: ExpiredEntry,
        expiring: &mut ExpiringRecord<Stamp>,
    ) -> ExpiredClear {
        let now = Stamp::read(self.owner);
        match expiring.decide(entry, &now) {
            ClearDecision::NotHeld => ExpiredClear::NotHeld,
            ClearDecision::Clear => {
                // SAFETY: `self` holds the clipboard open on this thread.
                if let Err(error) = unsafe { EmptyClipboard() } {
                    tracing::warn!(%error, "an expired clipboard entry could not be cleared");
                    return ExpiredClear::Failed(ClipboardError::Unavailable);
                }
                expiring.landed(None, now);
                ExpiredClear::Cleared
            }
        }
    }

    /// The clipboard's data in `format`, locked for a read; `None` where it
    /// holds none. An owner that renders on demand is asked here, and Win32
    /// gives up on it after thirty seconds.
    #[expect(
        clippy::unused_self,
        reason = "the session is the proof that this thread holds the clipboard open"
    )]
    fn data(&self, format: u32) -> Result<Option<LockedMemory<'_>>, ClipboardError> {
        // SAFETY: plain FFI calls with no pointer arguments of ours, made while
        // `self` holds the clipboard open on this thread; both are checked.
        let handle = unsafe {
            if IsClipboardFormatAvailable(format).is_err() {
                return Ok(None);
            }
            GetClipboardData(format)
        };
        let handle = handle.map_err(|error| {
            let failure = read_failure(&error);
            tracing::warn!(%error, ?failure, format, "failed to get the clipboard's data");
            failure
        })?;
        let global = HGLOBAL(handle.0);
        // SAFETY: a handle `GetClipboardData` returned for a format whose data
        // is global memory, which is every format this module reads. It stays
        // the clipboard's and is not freed before `EmptyClipboard` or
        // `CloseClipboard`, both of which need the session `LockedMemory` borrows.
        // A size or a lock that fails answers zero or null.
        let (start, len) = unsafe { (GlobalLock(global), GlobalSize(global)) };
        let Some(start) = NonNull::new(start.cast::<u8>()) else {
            tracing::warn!(format, "failed to lock the clipboard's data");
            return Err(ClipboardError::Unavailable);
        };
        Ok(Some(LockedMemory {
            global,
            start,
            len,
            _session: PhantomData,
        }))
    }

    /// The clipboard's text, its length in UTF-8 admitted by `admit` before it
    /// is decoded.
    fn text(
        &self,
        admit: impl FnOnce(usize) -> Result<(), ClipboardError>,
    ) -> Result<Option<String>, ClipboardError> {
        self.data(TEXT)?
            .map(|data| decode_text(data.bytes(), admit))
            .transpose()
    }

    fn html(&self, limits: TransferLimits) -> ClipboardPayloadRead {
        let Some(data) = self.named(cf_html::NAME, limits)? else {
            return Ok(None);
        };
        let markup = cf_html::decode(data.bytes()).ok_or(ClipboardError::Malformed)?;
        Ok(Some(TransferPayload::Html(markup.to_owned())))
    }

    /// HTML asked for as a media type is its markup, without the header the
    /// format carries it behind.
    fn media(&self, mime: &Mime, limits: TransferLimits) -> ClipboardPayloadRead {
        let Some(data) = self.named(format_name(mime), limits)? else {
            return if is_uri_list(mime) {
                self.files(limits)
            } else {
                Ok(None)
            };
        };
        let bytes = if is_html(mime) {
            let markup = cf_html::decode(data.bytes()).ok_or(ClipboardError::Malformed)?;
            markup.as_bytes()
        } else {
            data.bytes()
        };
        Ok(Some(TransferPayload::Custom {
            mime: mime.clone(),
            bytes: Arc::from(bytes),
        }))
    }

    /// The files another application copied, as a URI list.
    fn files(&self, limits: TransferLimits) -> ClipboardPayloadRead {
        let Some(data) = self.data(FILES)? else {
            return Ok(None);
        };
        admit_bytes(data.bytes().len(), limits)?;
        let list = file_drop::decode(data.bytes()).ok_or(ClipboardError::Malformed)?;
        if let TransferPayload::Custom { bytes, .. } = &list {
            admit_bytes(bytes.len(), limits)?;
        }
        Ok(Some(list))
    }

    /// The clipboard's data in the format registered as `name`, admitted under
    /// `limits`. A name Windows cannot register is on no clipboard.
    fn named(
        &self,
        name: &str,
        limits: TransferLimits,
    ) -> Result<Option<LockedMemory<'_>>, ClipboardError> {
        let Ok(format) = registered(name) else {
            return Ok(None);
        };
        let data = self.data(format)?;
        if let Some(data) = &data {
            admit_bytes(data.bytes().len(), limits)?;
        }
        Ok(data)
    }

    /// Replace what the clipboard holds with `write`, or say why it could not.
    ///
    /// Every format is registered and its memory made before the clipboard is
    /// emptied, so a write that cannot be made whole leaves the clipboard as it
    /// was. Once it is emptied, only Win32 itself can fail the write
    /// (`SetClipboardData` refusing a handle): the clipboard then holds what
    /// went before the refused format, the markers of a concealed write first.
    #[expect(
        clippy::unused_self,
        reason = "the session is the proof that this thread holds the clipboard open"
    )]
    fn write(&self, write: ClipboardWrite) -> ClipboardWritten {
        let concealed = write.is_concealed();
        let (text, extra) = write.into_parts();
        // The markers go first: a concealed write the clipboard could not
        // mark leaves no text behind rather than publish the secret to the
        // clipboard's history (ADR-0152 §6).
        let mut formats = Vec::with_capacity(CONCEALMENT_FORMATS.len() + 1 + extra.len());
        if concealed {
            for name in CONCEALMENT_FORMATS {
                formats.push(PreparedFormat::try_new(
                    registered(name)?,
                    &EXCLUDE.to_le_bytes(),
                )?);
            }
        }
        // Encoded straight into the clipboard's memory: the request's text
        // is the one other copy, and it goes before the clipboard is emptied.
        formats.push(PreparedFormat::utf16(TEXT, &text)?);
        drop(text);
        for payload in extra {
            let prepared_format = match payload {
                TransferPayload::Text(text) => PreparedFormat::utf16(TEXT, &text)?,
                TransferPayload::Html(markup) => PreparedFormat::html(&markup)?,
                TransferPayload::Custom { mime, bytes } if is_html(&mime) => {
                    PreparedFormat::html(&String::from_utf8_lossy(&bytes))?
                }
                TransferPayload::Custom { mime, bytes } => {
                    let list = PreparedFormat::try_new(registered(format_name(&mime))?, &bytes)?;
                    let is_files = is_uri_list(&mime);
                    let payload = TransferPayload::Custom { mime, bytes };
                    if is_files && let Some(files) = file_drop::encode(&payload) {
                        formats.push(PreparedFormat::try_new(FILES, &files)?);
                    }
                    list
                }
            };
            formats.push(prepared_format);
        }

        // SAFETY: `self` holds the clipboard open on this thread.
        if let Err(error) = unsafe { EmptyClipboard() } {
            tracing::error!(%error, "failed to empty the clipboard for a write");
            return Err(ClipboardError::Unavailable);
        }
        for prepared_format in formats {
            let format = prepared_format.format;
            // SAFETY: the clipboard is open on this thread and emptied above.
            if !unsafe { prepared_format.hand_over() } {
                tracing::error!(format, "Win32 refused a clipboard format after emptying it");
                return Err(ClipboardError::Unavailable);
            }
        }
        Ok(())
    }
}

impl Drop for ClipboardSession {
    fn drop(&mut self) {
        // SAFETY: `CloseClipboard` takes no arguments; a session exists only
        // after a successful `OpenClipboard` on this thread, so this always
        // closes a clipboard this thread holds open. The result is discarded:
        // `Drop` cannot return it and nothing would recover; an unbalanced
        // close would surface as the next `OpenClipboard` failing, not as
        // memory unsafety here.
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

/// The clipboard's memory in one format, locked while it is read. It belongs to
/// whoever wrote it: its bytes are untrusted, and only as many as the
/// allocation has are ever reached. The lock is a count that the drop gives
/// back, a panicking subscriber's unwinding included.
struct LockedMemory<'session> {
    global: HGLOBAL,
    start: NonNull<u8>,
    len: usize,
    _session: PhantomData<&'session ClipboardSession>,
}

impl LockedMemory<'_> {
    fn bytes(&self) -> &[u8] {
        // SAFETY: `start` is what `GlobalLock` answered for `global`, whose
        // `len` bytes `GlobalSize` counted; the lock is held until `self`
        // drops, and the clipboard keeps the memory for the session it borrows.
        // Win32 hands each process its own copy, which nothing writes.
        unsafe { std::slice::from_raw_parts(self.start.as_ptr(), self.len) }
    }
}

impl Drop for LockedMemory<'_> {
    fn drop(&mut self) {
        // SAFETY: matches the `GlobalLock` this value was made from. The result
        // is discarded: it cannot tell "unlocked, success" from failure without
        // `GetLastError`, and nothing is left to do with the lock either way.
        let _ = unsafe { GlobalUnlock(self.global) };
    }
}

/// `CF_UNICODETEXT` up to its NUL, each unpaired surrogate as U+FFFD. The text
/// is measured in UTF-8 and admitted by `admit` before anything is allocated
/// for it; memory without a NUL is malformed.
fn decode_text(
    bytes: &[u8],
    admit: impl FnOnce(usize) -> Result<(), ClipboardError>,
) -> Result<String, ClipboardError> {
    let units = bytes.as_chunks::<2>().0;
    let Some(end) = units.iter().position(|unit| *unit == [0, 0]) else {
        tracing::warn!(
            len = bytes.len(),
            "the clipboard's text has no NUL within its memory"
        );
        return Err(ClipboardError::Malformed);
    };
    let decoded = || {
        char::decode_utf16(units[..end].iter().map(|unit| u16::from_le_bytes(*unit)))
            .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
    };
    let len = decoded().map(char::len_utf8).sum();
    admit(len)?;
    let mut text = String::with_capacity(len);
    text.extend(decoded());
    Ok(text)
}

/// [`admit_payload_bytes`] of a length in memory.
fn admit_bytes(len: usize, limits: TransferLimits) -> Result<(), ClipboardError> {
    admit_payload_bytes(len as u64, limits)
}

/// What a failed `GetClipboardData` answers: `Timeout` for the owner that
/// did not render its data in time (`ERROR_TIMEOUT`, after Win32's thirty
/// seconds), `Unavailable` for anything else.
fn read_failure(error: &windows::core::Error) -> ClipboardError {
    if error.code() == ERROR_TIMEOUT.to_hresult() {
        ClipboardError::Timeout
    } else {
        ClipboardError::Unavailable
    }
}

/// Whether `mime` is a list of files or links, whose local files go as
/// [`FILES`] too, the form Explorer reads and writes.
fn is_uri_list(mime: &Mime) -> bool {
    mime.essence() == "text/uri-list"
}

/// Whether `mime` is HTML, which has a form of its own on Windows
/// ([`cf_html`]).
fn is_html(mime: &Mime) -> bool {
    mime.as_str() == "text/html"
}

/// The name a media type's data is registered by: browsers and Office agreed on
/// one for PNG images.
fn format_name(mime: &Mime) -> &str {
    match mime.as_str() {
        "image/png" => "PNG",
        _ if is_html(mime) => cf_html::NAME,
        other => other,
    }
}

/// The clipboard format registered as `name`, which every process that asks for
/// the name shares. The session's table of them is finite: once it is full,
/// `Unavailable`.
pub(super) fn registered(name: &str) -> Result<u32, ClipboardError> {
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `wide` is a NUL-terminated UTF-16 string that outlives the call.
    match unsafe { RegisterClipboardFormatW(windows::core::PCWSTR(wide.as_ptr())) } {
        0 => {
            tracing::error!(name, "Windows registers no more clipboard formats");
            Err(ClipboardError::Unavailable)
        }
        format => Ok(format),
    }
}

/// The registered formats that keep an entry out of Windows' clipboard
/// history and cloud clipboard, each with the DWORD [`EXCLUDE`]: the
/// monitor-processing exclusion clipboard managers honour, and the two
/// formats Windows' own history reads.
pub(super) const CONCEALMENT_FORMATS: [&str; 3] = [
    "ExcludeClipboardContentFromMonitorProcessing",
    "CanIncludeInClipboardHistory",
    "CanUploadToCloudClipboard",
];

/// The DWORD each of [`CONCEALMENT_FORMATS`] holds: zero, "not allowed".
pub(super) const EXCLUDE: u32 = 0;

/// A test's switch that makes the next [`PreparedFormat::try_new`] fail, as an
/// exhausted global heap does.
#[cfg(test)]
pub(super) static FAIL_NEXT_PREPARE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// One format's bytes in global memory, ours until the clipboard takes it:
/// dropped unhanded, the memory is freed.
pub(super) struct PreparedFormat {
    format: u32,
    global: HGLOBAL,
}

impl PreparedFormat {
    /// Copy `bytes` into new global memory for `format`.
    pub(super) fn try_new(format: u32, bytes: &[u8]) -> Result<Self, ClipboardError> {
        Self::filled(format, bytes.len(), |memory| memory.copy_from_slice(bytes))
    }

    /// `markup` in the form HTML takes on Windows, in new global memory.
    fn html(markup: &str) -> Result<Self, ClipboardError> {
        Self::try_new(registered(cf_html::NAME)?, &cf_html::encode(markup))
    }

    /// `text` as NUL-terminated little-endian UTF-16 in new global memory
    /// for `format`, encoded straight into it.
    pub(super) fn utf16(format: u32, text: &str) -> Result<Self, ClipboardError> {
        let units = text.encode_utf16().count().saturating_add(1);
        let len = units
            .checked_mul(std::mem::size_of::<u16>())
            .ok_or(ClipboardError::Unavailable)?;
        Self::filled(format, len, |memory| {
            let wide = text.encode_utf16().chain(std::iter::once(0));
            for (slot, unit) in memory.as_chunks_mut::<2>().0.iter_mut().zip(wide) {
                slot.copy_from_slice(&unit.to_le_bytes());
            }
        })
    }

    /// New global memory of `len` bytes for `format`, written by `fill`
    /// while it is locked.
    fn filled(
        format: u32,
        len: usize,
        fill: impl FnOnce(&mut [u8]),
    ) -> Result<Self, ClipboardError> {
        #[cfg(test)]
        if FAIL_NEXT_PREPARE.swap(false, std::sync::atomic::Ordering::SeqCst) {
            return Err(ClipboardError::Unavailable);
        }
        // SAFETY: `GlobalAlloc` is asked for `len` zeroed bytes and checked,
        // so the matching `GlobalLock`'s non-null `ptr` is valid for reads
        // and writes of `len` initialized bytes (a `u8` has no alignment to
        // keep), and nothing else reaches the new allocation while the slice
        // made from it lives. `GlobalUnlock`'s
        // result is discarded: it cannot tell "unlocked, success" from
        // failure without `GetLastError`, and nothing is left to do with the
        // lock either way. A failure frees the allocation through `Drop`.
        unsafe {
            let global = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, len).map_err(|error| {
                tracing::error!(%error, "failed to allocate a clipboard format's memory");
                ClipboardError::Unavailable
            })?;
            let prepared_format = Self { format, global };
            let ptr = GlobalLock(global);
            if ptr.is_null() {
                tracing::error!("failed to lock a clipboard format's memory");
                return Err(ClipboardError::Unavailable);
            }
            fill(std::slice::from_raw_parts_mut(ptr.cast::<u8>(), len));
            let _ = GlobalUnlock(global);
            Ok(prepared_format)
        }
    }

    /// Put the memory on the clipboard; `false` if Win32 refused it, which
    /// frees it.
    ///
    /// # Safety
    ///
    /// The calling thread holds the clipboard open through a
    /// [`ClipboardSession`] whose `EmptyClipboard` succeeded.
    pub(super) unsafe fn hand_over(self) -> bool {
        let this = ManuallyDrop::new(self);
        // SAFETY: the caller holds the clipboard open and emptied, as
        // `SetClipboardData` requires; on success the clipboard owns the
        // memory, which is why `this` is not dropped. On failure it is still
        // ours, and freed here once.
        unsafe {
            if SetClipboardData(this.format, Some(HANDLE(this.global.0))).is_ok() {
                return true;
            }
            let _ = GlobalFree(Some(this.global));
        }
        false
    }
}

impl Drop for PreparedFormat {
    fn drop(&mut self) {
        // SAFETY: the memory was never handed to the clipboard, so it is ours
        // and freed once. The result is discarded because the wrapper maps
        // its NULL success return to `Err`.
        unsafe {
            let _ = GlobalFree(Some(self.global));
        }
    }
}

#[cfg(test)]
mod tests;
