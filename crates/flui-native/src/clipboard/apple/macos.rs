//! macOS clipboard implementation using `NSPasteboard`.
//!
//! # Thread model
//!
//! Every `NSPasteboard` IPC operation runs serially on a dedicated background
//! worker thread ([`AppleClipboardWorker`]) rather than on the owner/main
//! thread. A lazy `NSPasteboardItemDataProvider` or Universal Clipboard handoff
//! from another process therefore never blocks the UI loop, while reads,
//! writes, and conditional clears stay strictly FIFO-ordered.
//!
//! No raw Objective-C object crosses threads: the pasteboard is resolved inside
//! `autoreleasepool` on the worker thread for each operation.

use std::sync::Arc;
use std::time::Duration;

use flui_platform::{
    ClipboardAsk, ClipboardError, ClipboardFormat, ClipboardPayloadRead, ClipboardRead,
    ClipboardWrite, ClipboardWritten, Concealment, ExpiryClearing, capability::Resolver,
    transfer::data::TransferPayload,
};
use objc2::rc::Retained;
use objc2_app_kit::{NSPasteboard, NSPasteboardContentsOptions, NSPasteboardType};
use objc2_foundation::{NSData, NSString};

use crate::host::{
    ClearDecision, ExpiredClear, ExpiredEntry, ExpiringRecord, NativeClipboard,
    admit_payload_bytes, admit_text, host_text,
};
use crate::owner::apple::MacOSLoop;

use super::worker::{AppleClipboardWorker, ApplePasteboardOps, uti_for_format, uti_for_mime};

/// macOS `NSPasteboard`-backed clipboard driven on a dedicated background
/// worker thread.
pub struct MacOSClipboard {
    worker: AppleClipboardWorker,
    #[cfg(test)]
    pasteboard: Option<String>,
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

/// Resolve the pasteboard object for a board name on the worker thread.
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
    pasteboard: Option<String>,
    expiring: ExpiringRecord<isize>,
}

impl MacOSPasteboard {
    fn with_pasteboard<R>(&self, f: impl FnOnce(&NSPasteboard) -> R) -> R {
        objc2::rc::autoreleasepool(|_pool| f(&resolve(self.pasteboard.as_deref())))
    }
}

impl ApplePasteboardOps for MacOSPasteboard {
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

    fn read_payload(&mut self, ask: &ClipboardAsk) -> ClipboardPayloadRead {
        self.with_pasteboard(|pasteboard| {
            let Some(types) = pasteboard.types() else {
                return Ok(None);
            };
            for fmt in ask.formats() {
                let uti_str = uti_for_format(fmt);
                if uti_str.is_empty() {
                    continue;
                }
                let uti = NSPasteboardType::from_str(uti_str);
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
                        let html = ns_string.to_string();
                        admit_payload_bytes(html.len() as u64, ask.limits())?;
                        return Ok(Some(TransferPayload::Html(html)));
                    }
                    ClipboardFormat::Media(mime) => {
                        let Some(data) = pasteboard.dataForType(&uti) else {
                            continue;
                        };
                        admit_payload_bytes(data.len() as u64, ask.limits())?;
                        let bytes = Arc::<[u8]>::from(data.to_vec());
                        return Ok(Some(TransferPayload::Custom {
                            mime: mime.clone(),
                            bytes,
                        }));
                    }
                    _ => {}
                }
            }
            Ok(None)
        })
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
                match payload {
                    TransferPayload::Text(t) => {
                        let s = NSString::from_str(&t);
                        let _ = pasteboard.setString_forType(&s, &string_type);
                    }
                    TransferPayload::Html(html) => {
                        let s = NSString::from_str(&html);
                        let html_type = NSPasteboardType::from_str("public.html");
                        let _ = pasteboard.setString_forType(&s, &html_type);
                    }
                    TransferPayload::Custom { mime, bytes } => {
                        let uti = NSPasteboardType::from_str(uti_for_mime(&mime));
                        let data = NSData::with_bytes(&bytes);
                        let _ = pasteboard.setData_forType(Some(&data), &uti);
                    }
                }
            }

            Ok(pasteboard.changeCount())
        })?;
        self.expiring.landed(entry, count);
        Ok(())
    }

    fn clear_expired(&mut self, entry: ExpiredEntry) -> ExpiredClear {
        let count = self.with_pasteboard(|pasteboard| pasteboard.changeCount());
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

impl MacOSClipboard {
    /// Create a new clipboard instance backed by the general pasteboard on a
    /// dedicated background worker thread.
    pub fn new() -> Self {
        tracing::debug!("Created macOS clipboard (NSPasteboard worker)");
        Self {
            worker: AppleClipboardWorker::spawn(
                "flui-macos-clipboard",
                MacOSPasteboard {
                    pasteboard: None,
                    expiring: ExpiringRecord::default(),
                },
            ),
            #[cfg(test)]
            pasteboard: None,
        }
    }

    #[cfg(test)]
    fn for_test(name: impl Into<String>) -> Self {
        let name = name.into();
        Self {
            worker: AppleClipboardWorker::spawn(
                "flui-macos-clipboard-test",
                MacOSPasteboard {
                    pasteboard: Some(name.clone()),
                    expiring: ExpiringRecord::default(),
                },
            ),
            pasteboard: Some(name),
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
        self.worker.read_text(answer);
    }

    fn read(&self, ask: ClipboardAsk, answer: Resolver<ClipboardPayloadRead>) {
        self.worker.read(ask, answer);
    }

    fn write(&self, write: ClipboardWrite, answer: Resolver<ClipboardWritten>) {
        self.worker.write(write, answer);
    }

    fn concealment(&self) -> Concealment {
        Concealment::Honored
    }

    fn expiry_clearing(&self) -> ExpiryClearing {
        ExpiryClearing::AtTimeAndLock
    }

    fn clear_expired(&self, entry: ExpiredEntry, answer: Resolver<ExpiredClear>) {
        self.worker.clear_expired(entry, answer);
    }

    fn clear_expired_before_exit(&self, within: Duration) -> ExpiredClear {
        self.worker.clear_expired_before_exit(within)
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
            crate::testing::clipboard::a_concealed_write_stays_out_of_history(&clipboard, |cb| {
                crate::testing::clipboard::read_within(cb, Duration::from_secs(2))
            },),
            Ok(())
        );
        let marked = objc2::rc::autoreleasepool(|_pool| {
            let pasteboard = resolve(clipboard.pasteboard.as_deref());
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
                    crate::testing::clipboard::read_within(&clipboard, Duration::from_secs(2))
                        .expect("a pasteboard read on the worker succeeds");
                assert!(
                    read.is_some(),
                    "Read must never be None on the serialized worker"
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
            crate::testing::clipboard::read_within(&final_guard, Duration::from_secs(2))
                .ok()
                .flatten()
                .as_deref(),
            Some("final")
        );
    }
}
