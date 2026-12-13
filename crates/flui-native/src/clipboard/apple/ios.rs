//! iOS clipboard (`UIPasteboard`).
//!
//! Every `UIPasteboard` operation runs serially on a dedicated background
//! worker thread ([`AppleClipboardWorker`]) rather than on the UIKit main
//! thread. Lazily loaded `NSItemProvider` items and Universal Clipboard
//! handoffs therefore never stall the UI loop while reads, writes, and
//! conditional clears remain strictly FIFO-ordered.

#![expect(
    unsafe_code,
    reason = "calls UIKit pasteboard selectors directly, which have no safe wrapper"
)]

use std::sync::Arc;
use std::time::Duration;

use flui_platform::{
    ClipboardAsk, ClipboardEntryId, ClipboardError, ClipboardFormat, ClipboardPayloadRead,
    ClipboardRead, ClipboardWrite, ClipboardWritten, Concealment, ExpiryClearing,
    capability::Resolver, transfer::data::TransferPayload,
};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_foundation::{NSArray, NSData, NSDate, NSDictionary, NSNumber, NSString};
use objc2_ui_kit::{
    UIPasteboard, UIPasteboardOption, UIPasteboardOptionExpirationDate, UIPasteboardOptionLocalOnly,
};

use crate::host::{
    self, ClearDecision, ExpiredClear, ExpiredEntry, ExpiringRecord, NativeClipboard,
    admit_payload_bytes, admit_text, host_text,
};
use crate::owner::apple::IOSLoop;

use super::worker::{AppleClipboardWorker, ApplePasteboardOps, uti_for_format, uti_for_mime};

/// iOS clipboard backed by `UIPasteboard.generalPasteboard` on a dedicated
/// background worker thread.
pub struct IOSClipboard {
    worker: AppleClipboardWorker,
}

impl std::fmt::Debug for IOSClipboard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IOSClipboard").finish_non_exhaustive()
    }
}

struct IOSPasteboard {
    expiring: ExpiringRecord<isize>,
}

impl IOSPasteboard {
    fn landed(&mut self, pasteboard: &UIPasteboard, entry: Option<ClipboardEntryId>) {
        // SAFETY: `changeCount` is a documented thread-safe getter on
        // `UIPasteboard`.
        let count = unsafe { pasteboard.changeCount() };
        self.expiring.landed(entry, count);
    }
}

impl ApplePasteboardOps for IOSPasteboard {
    fn read_text(&mut self) -> ClipboardRead {
        objc2::rc::autoreleasepool(|_pool| {
            let pasteboard = UIPasteboard::generalPasteboard();
            // SAFETY: `string` is a documented getter on `UIPasteboard`.
            let Some(string) = (unsafe { pasteboard.string() }) else {
                return Ok(None);
            };
            admit_text(string.length())?;
            host_text(string.to_string())
        })
    }

    fn read_payload(&mut self, ask: &ClipboardAsk) -> ClipboardPayloadRead {
        objc2::rc::autoreleasepool(|_pool| {
            let pasteboard = UIPasteboard::generalPasteboard();
            for fmt in ask.formats() {
                let uti_str = uti_for_format(fmt);
                if uti_str.is_empty() {
                    continue;
                }
                match fmt {
                    ClipboardFormat::Text => {
                        // SAFETY: `string` is a documented getter on `UIPasteboard`.
                        let Some(string) = (unsafe { pasteboard.string() }) else {
                            continue;
                        };
                        admit_payload_bytes(string.length() as u64, ask.limits())?;
                        let text = string.to_string();
                        admit_payload_bytes(text.len() as u64, ask.limits())?;
                        return Ok(Some(TransferPayload::Text(text)));
                    }
                    ClipboardFormat::Html => {
                        let uti = NSString::from_str(uti_str);
                        // SAFETY: `dataForPasteboardType:` is a documented getter.
                        let Some(data) = (unsafe { pasteboard.dataForPasteboardType(&uti) }) else {
                            continue;
                        };
                        admit_payload_bytes(data.len() as u64, ask.limits())?;
                        let html = String::from_utf8(data.to_vec())
                            .map_err(|_| ClipboardError::Malformed)?;
                        return Ok(Some(TransferPayload::Html(html)));
                    }
                    ClipboardFormat::Media(mime) => {
                        let uti = NSString::from_str(uti_str);
                        // SAFETY: `dataForPasteboardType:` is a documented getter.
                        let Some(data) = (unsafe { pasteboard.dataForPasteboardType(&uti) }) else {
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
        objc2::rc::autoreleasepool(|_pool| {
            let pasteboard = UIPasteboard::generalPasteboard();
            let concealed = write.is_concealed();
            let expiry = write.expiry();
            let entry = write.entry();
            let (text, extra) = write.into_parts();

            if !concealed && extra.is_empty() {
                let string = NSString::from_str(&text);
                // SAFETY: `setString:` is a documented setter on `UIPasteboard`.
                unsafe { pasteboard.setString(Some(&string)) };
                self.landed(&pasteboard, None);
                return Ok(());
            }

            let mut keys: Vec<Retained<NSString>> = Vec::with_capacity(1 + extra.len());
            let mut vals: Vec<Retained<AnyObject>> = Vec::with_capacity(1 + extra.len());
            keys.push(NSString::from_str("public.utf8-plain-text"));
            vals.push(Retained::into_super(Retained::into_super(
                NSString::from_str(&text),
            )));

            for payload in extra {
                match payload {
                    TransferPayload::Text(t) => {
                        keys[0] = NSString::from_str("public.utf8-plain-text");
                        vals[0] =
                            Retained::into_super(Retained::into_super(NSString::from_str(&t)));
                    }
                    TransferPayload::Html(html) => {
                        keys.push(NSString::from_str("public.html"));
                        vals.push(Retained::into_super(Retained::into_super(
                            NSData::with_bytes(html.as_bytes()),
                        )));
                    }
                    TransferPayload::Custom { mime, bytes } => {
                        keys.push(NSString::from_str(uti_for_mime(&mime)));
                        vals.push(Retained::into_super(Retained::into_super(
                            NSData::with_bytes(&bytes),
                        )));
                    }
                }
            }

            let key_refs: Vec<&NSString> = keys.iter().map(Retained::as_ref).collect();
            let val_refs: Vec<&AnyObject> = vals.iter().map(Retained::as_ref).collect();
            let item = NSDictionary::<NSString, AnyObject>::from_slices(&key_refs, &val_refs);
            let items = NSArray::from_retained_slice(&[item]);

            if !concealed {
                // SAFETY: `setItems:` takes an array of item dictionaries.
                unsafe { pasteboard.setItems(&items) };
                self.landed(&pasteboard, None);
                return Ok(());
            }

            let local = NSNumber::numberWithBool(true);
            let local: &AnyObject = &local;
            let expires =
                expiry.map(|after| NSDate::dateWithTimeIntervalSinceNow(after.get().as_secs_f64()));
            // SAFETY: `UIPasteboardOptionLocalOnly` and
            // `UIPasteboardOptionExpirationDate` are immutable UIKit constants;
            // `setItems:options:` takes an array of item dictionaries and an
            // options dictionary.
            unsafe {
                let options = match &expires {
                    Some(date) => {
                        let date: &AnyObject = date;
                        NSDictionary::<UIPasteboardOption, AnyObject>::from_slices(
                            &[
                                UIPasteboardOptionLocalOnly,
                                UIPasteboardOptionExpirationDate,
                            ],
                            &[local, date],
                        )
                    }
                    None => NSDictionary::<UIPasteboardOption, AnyObject>::from_slices(
                        &[UIPasteboardOptionLocalOnly],
                        &[local],
                    ),
                };
                pasteboard.setItems_options(&items, &options);
            }
            self.landed(&pasteboard, entry);
            Ok(())
        })
    }

    fn clear_expired(&mut self, entry: ExpiredEntry) -> ExpiredClear {
        objc2::rc::autoreleasepool(|_pool| {
            let pasteboard = UIPasteboard::generalPasteboard();
            // SAFETY: `changeCount` is a documented getter.
            let count = unsafe { pasteboard.changeCount() };
            match self.expiring.decide(entry, &count) {
                ClearDecision::NotHeld => ExpiredClear::NotHeld,
                ClearDecision::Clear => {
                    self.expiring.landed(None, count);
                    let none = NSArray::<NSDictionary<NSString, AnyObject>>::new();
                    // SAFETY: `setItems:` takes an array of item dictionaries, here empty.
                    unsafe { pasteboard.setItems(&none) };
                    ExpiredClear::Cleared
                }
            }
        })
    }
}

impl IOSClipboard {
    /// Create the clipboard handle backed by a dedicated background worker
    /// thread.
    pub fn new() -> Self {
        Self {
            worker: AppleClipboardWorker::spawn(
                "flui-ios-clipboard",
                IOSPasteboard {
                    expiring: ExpiringRecord::default(),
                },
            ),
        }
    }
}

impl Default for IOSClipboard {
    fn default() -> Self {
        Self::new()
    }
}

impl host::Clipboard<IOSLoop> for IOSClipboard {
    fn clipboard(_: &IOSLoop) -> std::rc::Rc<dyn NativeClipboard> {
        std::rc::Rc::new(IOSClipboard::new())
    }
}

impl NativeClipboard for IOSClipboard {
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
        ExpiryClearing::AtTime
    }

    fn clear_expired(&self, entry: ExpiredEntry, answer: Resolver<ExpiredClear>) {
        self.worker.clear_expired(entry, answer);
    }

    fn clear_expired_before_exit(&self, within: Duration) -> ExpiredClear {
        self.worker.clear_expired_before_exit(within)
    }
}
