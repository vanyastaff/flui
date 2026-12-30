//! macOS clipboard implementation using `NSPasteboard`.
//!
//! # Thread model
//!
//! Every `NSPasteboard` IPC operation runs serially on the process's one background
//! pasteboard thread ([`QueuedClipboard`]) rather than on the owner or main
//! thread. A lazy `NSPasteboardItemDataProvider` or Universal Clipboard handoff
//! from another process therefore never blocks the UI loop, while reads,
//! writes, and conditional clears stay strictly FIFO-ordered.
//!
//! No raw Objective-C object crosses threads: the pasteboard is resolved inside
//! `autoreleasepool` on the thread for each operation.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use flui_platform::{
    ClipboardAsk, ClipboardError, ClipboardFormat, ClipboardPayloadRead, ClipboardRead,
    ClipboardWrite, ClipboardWritten, Concealment, ExpiryClearing,
    capability::Resolver,
    transfer::data::{Mime, TransferLimits, TransferPayload},
};
use objc2::ClassType;
use objc2::rc::Retained;
use objc2_app_kit::{NSPasteboard, NSPasteboardContentsOptions, NSPasteboardType};
use objc2_foundation::{NSArray, NSData, NSString, NSURL};

use crate::clipboard::lane::{PayloadRead, ServedClipboard};
use crate::host::{
    ClearDecision, ExpiredClear, ExpiredEntry, ExpiringRecord, NativeClipboard,
    admit_payload_bytes, admit_text, host_text,
};
use crate::owner::apple::MacOSLoop;

use super::markup::{HTML, marked, unmarked, unmarked_text};
use super::one_url;
use super::uti::{item_type_of, uti_for_format, uti_for_mime};
use crate::clipboard::lane::thread::QueuedClipboard;

/// macOS `NSPasteboard`-backed clipboard driven on the process's
/// pasteboard thread.
pub struct MacOSClipboard {
    pasteboard: QueuedClipboard,
    #[cfg(test)]
    board: Option<String>,
}

impl std::fmt::Debug for MacOSClipboard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MacOSClipboard").finish_non_exhaustive()
    }
}

/// The plain-text pasteboard UTI (`NSPasteboardTypeString`).
fn string_type() -> Retained<NSPasteboardType> {
    NSPasteboardType::from_str("public.utf8-plain-text")
}

/// Resolve the pasteboard object for a board name on the thread.
fn resolve(name: Option<&str>) -> Retained<NSPasteboard> {
    match name {
        None => NSPasteboard::generalPasteboard(),
        Some(name) => {
            let ns_name = NSString::from_str(name);
            NSPasteboard::pasteboardWithName(&ns_name)
        }
    }
}

struct MacOSPasteboard {
    board: Option<String>,
    /// What a drop reads of a drag's pasteboard; `None` for a clipboard.
    dropped: Option<DropHeld>,
    expiring: ExpiringRecord<isize>,
}

/// A drop's part of its drag's pasteboard.
struct DropHeld {
    /// The pasteboard is read only while it holds what it held at this change count.
    change_count: isize,
    /// The target is done with the drop: nobody waits for a read still queued.
    concluded: Arc<AtomicBool>,
}

impl DropHeld {
    fn is_over(&self, pasteboard: &NSPasteboard) -> bool {
        self.concluded.load(Ordering::Relaxed) || pasteboard.changeCount() != self.change_count
    }
}

impl MacOSPasteboard {
    fn with_pasteboard<R>(&self, f: impl FnOnce(&NSPasteboard) -> R) -> R {
        objc2::rc::autoreleasepool(|_pool| f(&resolve(self.board.as_deref())))
    }
}

impl ServedClipboard for MacOSPasteboard {
    fn read_text(&mut self) -> ClipboardRead {
        self.with_pasteboard(|pasteboard| {
            let string_type = string_type();
            let Some(types) = pasteboard.types() else {
                return Ok(None);
            };
            if !types.iter().any(|t| *t == *string_type) {
                return Ok(None);
            }
            let Some(ns_string) = pasteboard.stringForType(&string_type) else {
                return Ok(None);
            };
            admit_text(ns_string.length())?;
            host_text(ns_string.to_string())
        })
    }

    fn read(&mut self, ask: &ClipboardAsk) -> PayloadRead {
        let (board, dropped) = (self.board.as_deref(), self.dropped.as_ref());
        let read: ClipboardPayloadRead = objc2::rc::autoreleasepool(|_pool| {
            let pasteboard = resolve(board);
            let over = || dropped.is_some_and(|dropped| dropped.is_over(&pasteboard));
            if over() {
                return Ok(None);
            }
            let read = read_payload(&pasteboard, ask)?;
            // Another drag may have begun while its owner rendered this.
            Ok(read.filter(|_| !over()))
        });
        read.into()
    }

    fn write(&mut self, write: ClipboardWrite) -> ClipboardWritten {
        let concealed = write.is_concealed();
        let entry = write.entry();
        let (text, extra) = write.into_parts();
        let count = self.with_pasteboard(|pasteboard| {
            if concealed {
                pasteboard
                    .prepareForNewContentsWithOptions(NSPasteboardContentsOptions::CurrentHostOnly);
            } else {
                pasteboard.clearContents();
            }

            if concealed {
                let empty = NSString::new();
                for marker in CONCEALMENT_TYPES {
                    if !pasteboard.setString_forType(&empty, &NSPasteboardType::from_str(marker)) {
                        pasteboard.clearContents();
                        tracing::error!(
                            marker,
                            "a concealed clipboard write was dropped: its marker could not be set"
                        );
                        return Err(ClipboardError::Unavailable);
                    }
                }
            }

            let ns_string = NSString::from_str(&text);
            let string_type = string_type();
            if !pasteboard.setString_forType(&ns_string, &string_type) {
                tracing::error!(len = text.len(), "Failed to write text to clipboard");
                return Err(ClipboardError::Unavailable);
            }

            for payload in extra {
                let (landed, uti) = match &payload {
                    TransferPayload::Text(text) => {
                        let text = NSString::from_str(text);
                        (
                            pasteboard.setString_forType(&text, &string_type),
                            Retained::clone(&string_type),
                        )
                    }
                    TransferPayload::Html(html) => {
                        let html = NSData::with_bytes(&marked(html.as_bytes()));
                        let uti = NSPasteboardType::from_str("public.html");
                        (pasteboard.setData_forType(Some(&html), &uti), uti)
                    }
                    TransferPayload::Custom { mime, bytes } => {
                        let name = uti_for_mime(mime);
                        let one = one_url(mime, bytes);
                        let data = match one {
                            _ if name == HTML => NSData::with_bytes(&marked(bytes)),
                            Some((_, uri)) => NSData::with_bytes(uri.as_bytes()),
                            None => NSData::with_bytes(bytes),
                        };
                        let name = one.map_or(name, |(name, _)| name);
                        let uti = NSPasteboardType::from_str(name);
                        (pasteboard.setData_forType(Some(&data), &uti), uti)
                    }
                };
                if !landed {
                    tracing::error!(%uti, "the pasteboard refused a representation of a write");
                    return Err(ClipboardError::Unavailable);
                }
            }

            Ok(pasteboard.changeCount())
        })?;
        self.expiring.landed(entry, count);
        Ok(())
    }

    fn clear_expired(&mut self, entry: ExpiredEntry) -> ExpiredClear {
        let count = self.with_pasteboard(NSPasteboard::changeCount);
        match self.expiring.decide(entry, &count) {
            ClearDecision::NotHeld => ExpiredClear::NotHeld,
            ClearDecision::Clear => {
                self.expiring.landed(None, count);
                self.with_pasteboard(|pasteboard| {
                    pasteboard.clearContents();
                });
                ExpiredClear::Cleared
            }
        }
    }
}

/// The first of the formats of `ask` that `pasteboard` holds.
fn read_payload(pasteboard: &NSPasteboard, ask: &ClipboardAsk) -> ClipboardPayloadRead {
    let Some(types) = pasteboard.types() else {
        return Ok(None);
    };
    for fmt in ask.formats() {
        if let ClipboardFormat::Media(mime) = fmt
            && mime.essence() == "text/uri-list"
            // A list of several is one entry of the pasteboard as `write` leaves it, which no `NSURL`
            // reads: its bytes are taken below as they are.
            && !holds_a_list(pasteboard, ask.limits())?
            && let Some(read) = read_urls(pasteboard, mime, ask.limits())?
        {
            return Ok(Some(read));
        }
        let uti_str = uti_for_format(fmt);
        if uti_str.is_empty() {
            continue;
        }
        let named = |name: &str| types.iter().any(|t| t.to_string() == name);
        let uti = NSPasteboardType::from_str(uti_str);
        // A media type of an application's own, as a drag names it.
        let uti = match fmt {
            ClipboardFormat::Media(mime) if !named(uti_str) => {
                NSPasteboardType::from_str(&item_type_of(mime.as_str()))
            }
            _ => uti,
        };
        if !types.iter().any(|t| *t == *uti) {
            continue;
        }
        match fmt {
            ClipboardFormat::Text => {
                let Some(ns_string) = pasteboard.stringForType(&uti) else {
                    continue;
                };
                admit_payload_bytes(ns_string.length() as u64, ask.limits())?;
                let text = ns_string.to_string();
                admit_payload_bytes(text.len() as u64, ask.limits())?;
                return Ok(Some(TransferPayload::Text(text)));
            }
            ClipboardFormat::Html => {
                let Some(ns_string) = pasteboard.stringForType(&uti) else {
                    continue;
                };
                admit_payload_bytes(ns_string.length() as u64, ask.limits())?;
                let html = unmarked_text(ns_string.to_string());
                admit_payload_bytes(html.len() as u64, ask.limits())?;
                return Ok(Some(TransferPayload::Html(html)));
            }
            ClipboardFormat::Media(mime) => {
                let Some(data) = pasteboard.dataForType(&uti) else {
                    continue;
                };
                admit_payload_bytes(data.len() as u64, ask.limits())?;
                let data = data.to_vec();
                let bytes = if uti_str == HTML {
                    unmarked(&data)
                } else {
                    &data
                };
                let bytes = Arc::<[u8]>::from(bytes);
                return Ok(Some(TransferPayload::Custom {
                    mime: mime.clone(),
                    bytes,
                }));
            }
            _ => {}
        }
    }
    Ok(None)
}

/// Whether the entry for files is a URI list whole, as a clipboard write of one leaves it, and not the
/// one URL the system's own applications write.
///
/// # Errors
///
/// [`ClipboardError::TooLarge`] past `limits`, before its bytes are copied.
fn holds_a_list(pasteboard: &NSPasteboard, limits: TransferLimits) -> Result<bool, ClipboardError> {
    let uti = NSPasteboardType::from_str(uti_for_mime(&Mime::new("text/uri-list")));
    let Some(data) = pasteboard.dataForType(&uti) else {
        return Ok(false);
    };
    admit_payload_bytes(data.len() as u64, limits)?;
    Ok(data.to_vec().contains(&b'\n'))
}

/// The files and links `pasteboard` holds, one for each of its items, as a URI list
/// (`text/uri-list`, RFC 2483). A file is named by its path: Finder writes its reference, which
/// means nothing to anyone else.
fn read_urls(
    pasteboard: &NSPasteboard,
    mime: &Mime,
    limits: TransferLimits,
) -> ClipboardPayloadRead {
    let classes = NSArray::from_slice(&[NSURL::class()]);
    #[expect(
        unsafe_code,
        reason = "`objc2` cannot check that a class of the list reads itself from a pasteboard"
    )]
    // SAFETY: `NSURL` reads itself from a pasteboard (`NSPasteboardReading`), and no options are
    // passed.
    let read = unsafe { pasteboard.readObjectsForClasses_options(&classes, None) };
    let mut list = String::new();
    for item in read.iter().flatten() {
        let Ok(url) = item.downcast::<NSURL>() else {
            continue;
        };
        let path = url.isFileURL().then(|| url.filePathURL()).flatten();
        let Some(uri) = path.unwrap_or(url).absoluteString() else {
            continue;
        };
        // Measured before it is copied: a UTF-16 unit is a byte of the list or more.
        admit_payload_bytes((list.len() + uri.length()) as u64, limits)?;
        list.push_str(&uri.to_string());
        list.push_str("\r\n");
        admit_payload_bytes(list.len() as u64, limits)?;
    }
    Ok((!list.is_empty()).then(|| TransferPayload::Custom {
        mime: mime.clone(),
        bytes: Arc::from(list.into_bytes()),
    }))
}

/// What one drop left on the drag's pasteboard.
pub(crate) struct DroppedBoard {
    pasteboard: QueuedClipboard,
    concluded: Arc<AtomicBool>,
}

impl DroppedBoard {
    /// What the pasteboard `name` holds at its change count `held`.
    pub(crate) fn new(name: String, held: isize) -> Self {
        let concluded = Arc::new(AtomicBool::new(false));
        Self {
            pasteboard: QueuedClipboard::new(MacOSPasteboard {
                board: Some(name),
                dropped: Some(DropHeld {
                    change_count: held,
                    concluded: Arc::clone(&concluded),
                }),
                expiring: ExpiringRecord::default(),
            }),
            concluded,
        }
    }

    /// The target is done with the drop: a read not begun yet answers `None` without asking its source.
    pub(crate) fn conclude(&self) {
        self.concluded.store(true, Ordering::Relaxed);
    }

    /// The payload of `format`, read on the pasteboard thread while this one waits: `None` where
    /// the drop does not hold it, or another drag took the pasteboard.
    ///
    /// Its source renders it when it is asked, and may hang, so this never runs on the main thread.
    pub(crate) fn wait_for(
        &self,
        format: ClipboardFormat,
        limits: TransferLimits,
    ) -> ClipboardPayloadRead {
        self.pasteboard
            .wait_for(ClipboardAsk::new(vec![format], limits))
    }
}

impl MacOSClipboard {
    /// Create a new clipboard instance backed by the general pasteboard on the
    /// process's pasteboard thread.
    pub fn new() -> Self {
        tracing::debug!("Created macOS clipboard");
        Self {
            pasteboard: QueuedClipboard::new(MacOSPasteboard {
                board: None,
                dropped: None,
                expiring: ExpiringRecord::default(),
            }),
            #[cfg(test)]
            board: None,
        }
    }

    #[cfg(test)]
    fn for_test(name: impl Into<String>) -> Self {
        let name = name.into();
        Self {
            pasteboard: QueuedClipboard::new(MacOSPasteboard {
                board: Some(name.clone()),
                dropped: None,
                expiring: ExpiringRecord::default(),
            }),
            board: Some(name),
        }
    }
}

impl Default for MacOSClipboard {
    fn default() -> Self {
        Self::new()
    }
}

impl crate::host::Clipboard<MacOSLoop> for MacOSClipboard {
    fn clipboard(_: &MacOSLoop) -> std::rc::Rc<dyn NativeClipboard> {
        std::rc::Rc::new(MacOSClipboard::new())
    }
}

impl NativeClipboard for MacOSClipboard {
    fn read_text(&self, answer: Resolver<ClipboardRead>) {
        self.pasteboard.read_text(answer);
    }

    fn read(&self, ask: ClipboardAsk, answer: Resolver<ClipboardPayloadRead>) {
        self.pasteboard.read(ask, answer);
    }

    fn write(&self, write: ClipboardWrite, answer: Resolver<ClipboardWritten>) {
        self.pasteboard.write(write, answer);
    }

    fn concealment(&self) -> Concealment {
        Concealment::Honored
    }

    fn expiry_clearing(&self) -> ExpiryClearing {
        ExpiryClearing::AtTimeAndLock
    }

    fn clear_expired(&self, entry: ExpiredEntry, answer: Resolver<ExpiredClear>) {
        self.pasteboard.clear_expired(entry, answer);
    }

    fn clear_expired_before_exit(&self, within: Duration) -> ExpiredClear {
        self.pasteboard.clear_expired_before_exit(within)
    }
}

/// The pasteboard types nspasteboard.org defines for an entry a clipboard
/// manager keeps out of its history: concealed (a secret, never shown) and
/// transient (never recorded). Their value is unread; an empty string is
/// written.
const CONCEALMENT_TYPES: [&str; 2] = [
    "org.nspasteboard.ConcealedType",
    "org.nspasteboard.TransientType",
];

#[cfg(test)]
mod tests {
    use super::*;

    /// How long the pasteboard lane may take to answer.
    const ANSWER_WITHIN: Duration = Duration::from_secs(10);

    /// What `ask` is answered, settled as an owner turn settles it.
    fn settled<T: Send + 'static>(ask: impl FnOnce(Resolver<T>)) -> T {
        let owner = crate::testing::clipboard::SettlingOwner::new();
        let (mut done, answer) = owner.pending::<T>();
        ask(answer);
        owner
            .settle_within(&mut done, ANSWER_WITHIN)
            .expect("the pasteboard lane answers in time")
            .expect("the ask is answered, not abandoned")
    }

    /// Unique board name per test name and per test process.
    fn test_board(name: &str) -> String {
        format!("flui.clipboard.{name}.{}", std::process::id())
    }

    /// The scenario every host's clipboard runs: a concealed write pastes
    /// back, with the types that keep it out of a clipboard manager's
    /// history (ADR-0152 §6).
    #[test]
    fn a_concealed_write_stays_out_of_the_macos_history() {
        let board = test_board("concealed");
        let clipboard = MacOSClipboard::for_test(board);
        assert_eq!(
            crate::testing::clipboard::a_concealed_write_stays_out_of_history(
                &clipboard,
                crate::testing::clipboard::read_within(Duration::from_secs(2)),
            ),
            Ok(())
        );
        let marked = objc2::rc::autoreleasepool(|_pool| {
            let pasteboard = resolve(clipboard.board.as_deref());
            let types = pasteboard.types();
            CONCEALMENT_TYPES.iter().all(|marker| {
                types.as_ref().is_some_and(|types| {
                    types
                        .iter()
                        .any(|kind| *kind == *NSPasteboardType::from_str(marker))
                })
            })
        });
        assert!(marked, "the concealed and transient types are on the board");
    }

    #[test]
    fn test_concurrent_access_is_crash_free_and_serialized() {
        let board = test_board("hammer");
        let sentinel = "stable-sentinel";

        let sentinel_guard = MacOSClipboard::for_test(board.clone());
        crate::testing::clipboard::write_unobserved(
            &sentinel_guard,
            ClipboardWrite::text(sentinel),
        );

        let known_payloads: Vec<String> = std::iter::once(sentinel.to_string())
            .chain((0..8).map(|i| format!("payload-{i}")))
            .collect();

        let mut threads = Vec::new();
        for i in 0..8 {
            let clipboard = MacOSClipboard::for_test(board.clone());
            let known_payloads = known_payloads.clone();
            threads.push(std::thread::spawn(move || {
                crate::testing::clipboard::write_unobserved(
                    &clipboard,
                    ClipboardWrite::text(format!("payload-{i}")),
                );
                let read =
                    crate::testing::clipboard::read_within(Duration::from_secs(2))(&clipboard);
                assert!(
                    read.is_some(),
                    "Read must never be None on the serialized pasteboard thread"
                );
                assert!(
                    known_payloads
                        .iter()
                        .any(|p| Some(p.as_str()) == read.as_deref()),
                    "Read must be one of the known complete payloads, got {read:?}"
                );
            }));
        }
        for thread in threads {
            thread
                .join()
                .expect("hammer thread must finish without panicking");
        }

        let final_guard = MacOSClipboard::for_test(board);
        crate::testing::clipboard::write_unobserved(&final_guard, ClipboardWrite::text("final"));
        assert_eq!(
            crate::testing::clipboard::read_within(Duration::from_secs(2))(&final_guard).as_deref(),
            Some("final")
        );
    }

    /// What is written beside the text is read back through the system's
    /// pasteboard under its own type: the markup, a list of files, and the bytes of a media
    /// type the system has no name for. A read is held to its byte limit.
    #[test]
    fn markup_and_a_custom_type_cross_the_pasteboard_whole() {
        use flui_platform::transfer::data::{Mime, TransferLimits};

        let clipboard = MacOSClipboard::for_test(test_board("rich"));
        let custom = Mime::new("application/x-flui-clipboard-test");
        let list = Mime::new("text/uri-list");
        let uris: Arc<[u8]> = Arc::from(*b"file:///tmp/a\r\nfile:///tmp/b%20c\r\n");
        let bytes: Arc<[u8]> = Arc::from([0xDE_u8, 0xAD, 0x00, 0xEF, 0x42]);
        crate::testing::clipboard::write_unobserved(
            &clipboard,
            ClipboardWrite::text("plain")
                .with(TransferPayload::Html("<b>marked</b>".into()))
                .with(TransferPayload::Custom {
                    mime: custom.clone(),
                    bytes: Arc::clone(&bytes),
                })
                .with(TransferPayload::Custom {
                    mime: list.clone(),
                    bytes: Arc::clone(&uris),
                }),
        );
        let read = |formats: Vec<ClipboardFormat>, limits: TransferLimits| {
            settled(|answer| clipboard.read(ClipboardAsk::new(formats, limits), answer))
        };
        assert_eq!(
            read(
                vec![
                    ClipboardFormat::Media(Mime::new("image/png")),
                    ClipboardFormat::Html,
                    ClipboardFormat::Text,
                ],
                TransferLimits::default(),
            ),
            Ok(Some(TransferPayload::Html("<b>marked</b>".into()))),
            "no image is there, and the markup is asked before the text"
        );
        assert_eq!(
            read(
                vec![ClipboardFormat::Media(custom.clone())],
                TransferLimits::default(),
            ),
            Ok(Some(TransferPayload::Custom {
                mime: custom.clone(),
                bytes,
            }))
        );
        assert_eq!(
            read(
                vec![ClipboardFormat::Media(custom)],
                TransferLimits::default().with_max_bytes(2),
            ),
            Err(ClipboardError::TooLarge)
        );
        assert_eq!(
            crate::testing::clipboard::read_within(ANSWER_WITHIN)(&clipboard).as_deref(),
            Some("plain")
        );
        assert_eq!(
            read(
                vec![ClipboardFormat::Media(list.clone())],
                TransferLimits::default(),
            ),
            Ok(Some(TransferPayload::Custom {
                mime: list,
                bytes: uris,
            })),
            "a list of files copied here pastes back as it was"
        );
    }

    /// A read that reaches the pasteboard after its drop was concluded asks the source nothing, and
    /// one after another drag took the pasteboard gives none of that drag's data.
    #[test]
    fn a_drop_is_read_until_it_is_concluded_or_another_drag_begins() {
        let name = test_board("dropped");
        let put = |text: &str| {
            objc2::rc::autoreleasepool(|_pool| {
                let pasteboard = resolve(Some(&name));
                pasteboard.clearContents();
                assert!(pasteboard.setString_forType(&NSString::from_str(text), &string_type()));
                DroppedBoard::new(name.clone(), pasteboard.changeCount())
            })
        };
        let read =
            |board: &DroppedBoard| board.wait_for(ClipboardFormat::Text, TransferLimits::default());
        let first = put("first");
        assert_eq!(
            read(&first),
            Ok(Some(TransferPayload::Text("first".into())))
        );
        let second = put("second");
        assert_eq!(read(&first), Ok(None), "the pasteboard is another drag's");
        assert_eq!(
            read(&second),
            Ok(Some(TransferPayload::Text("second".into())))
        );
        second.conclude();
        assert_eq!(read(&second), Ok(None), "nobody waits for it");
    }

    /// An expiring entry is cleared while the pasteboard still holds it, and
    /// neither twice nor from under a later copy: the change count tells
    /// another owner's copy from the application's own.
    #[test]
    fn an_expiring_entry_clears_only_while_the_pasteboard_still_holds_it() {
        let clipboard = MacOSClipboard::for_test(test_board("expiring"));
        let read = || crate::testing::clipboard::read_within(ANSWER_WITHIN)(&clipboard);
        let expiring = || {
            let write = ClipboardWrite::text("expiring secret").expires_after(
                flui_platform::ClipboardExpiry::try_new(Duration::from_secs(30))
                    .expect("thirty seconds expire"),
            );
            let entry = write.entry().expect("an expiring write");
            crate::testing::clipboard::write_unobserved(&clipboard, write);
            entry
        };
        let clear =
            |entry| settled(|answer| clipboard.clear_expired(ExpiredEntry::Entry(entry), answer));

        let entry = expiring();
        assert_eq!(read().as_deref(), Some("expiring secret"));
        assert_eq!(clear(entry), ExpiredClear::Cleared);
        assert_eq!(read(), None, "the entry is gone");
        assert_eq!(clear(entry), ExpiredClear::NotHeld, "cleared once");

        let entry = expiring();
        assert_eq!(read().as_deref(), Some("expiring secret"));
        objc2::rc::autoreleasepool(|_pool| {
            let pasteboard = resolve(clipboard.board.as_deref());
            pasteboard.clearContents();
            assert!(
                pasteboard.setString_forType(&NSString::from_str("another's copy"), &string_type())
            );
        });
        assert_eq!(clear(entry), ExpiredClear::NotHeld);
        assert_eq!(
            read().as_deref(),
            Some("another's copy"),
            "the later copy survives"
        );

        let _entry = expiring();
        assert_eq!(
            clipboard.clear_expired_before_exit(ANSWER_WITHIN),
            ExpiredClear::Cleared
        );
        assert_eq!(read(), None);
    }
}
