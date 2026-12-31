//! iOS clipboard (`UIPasteboard`).
//!
//! Every `UIPasteboard` operation runs serially on the process's one background
//! pasteboard thread ([`QueuedClipboard`]) rather than on the UIKit main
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
    capability::Resolver,
    transfer::data::{TransferLimits, TransferPayload},
};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_foundation::{NSArray, NSData, NSDate, NSDictionary, NSNumber, NSString};
use objc2_ui_kit::{
    UIPasteboard, UIPasteboardOption, UIPasteboardOptionExpirationDate, UIPasteboardOptionLocalOnly,
};

use crate::clipboard::lane::{PayloadRead, ServedClipboard};
use crate::host::{
    self, ClearDecision, ExpiredClear, ExpiredEntry, ExpiringRecord, NativeClipboard,
    admit_payload_bytes, admit_text, host_text,
};
use crate::owner::apple::IOSLoop;

use super::markup::{HTML, marked, unmarked, unmarked_text};
use super::one_url;
use super::uti::{uti_for_format, uti_for_mime};
use crate::clipboard::lane::thread::QueuedClipboard;

/// iOS clipboard backed by `UIPasteboard.generalPasteboard` on the process's
/// pasteboard thread.
pub struct IOSClipboard {
    pasteboard: QueuedClipboard,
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

impl ServedClipboard for IOSPasteboard {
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

    fn read(&mut self, ask: &ClipboardAsk) -> PayloadRead {
        let read: ClipboardPayloadRead = objc2::rc::autoreleasepool(|_pool| {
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
                        let Some(data) = pasteboard.dataForPasteboardType(&uti) else {
                            continue;
                        };
                        admit_payload_bytes(data.len() as u64, ask.limits())?;
                        let html = String::from_utf8(data.to_vec())
                            .map_err(|_| ClipboardError::Malformed)?;
                        let html = unmarked_text(html);
                        return Ok(Some(TransferPayload::Html(html)));
                    }
                    ClipboardFormat::Media(mime) => {
                        if mime.essence() == "text/uri-list"
                            // A list of several, as `write` leaves it, is one entry that no URL
                            // reads: its bytes are taken below as they are.
                            && !holds_a_list(&pasteboard, uti_str, ask.limits())?
                            && let Some(list) = copied_uris(&pasteboard, ask.limits())?
                        {
                            return Ok(Some(TransferPayload::Custom {
                                mime: mime.clone(),
                                bytes: Arc::from(list.into_bytes()),
                            }));
                        }
                        let uti = NSString::from_str(uti_str);
                        let Some(data) = pasteboard.dataForPasteboardType(&uti) else {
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
        });
        read.into()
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
                            NSData::with_bytes(&marked(html.as_bytes())),
                        )));
                    }
                    TransferPayload::Custom { mime, bytes } => {
                        let name = uti_for_mime(&mime);
                        let one = one_url(&mime, &bytes);
                        let data = match one {
                            _ if name == HTML => NSData::with_bytes(&marked(&bytes)),
                            Some((_, uri)) => NSData::with_bytes(uri.as_bytes()),
                            None => NSData::with_bytes(&bytes),
                        };
                        keys.push(NSString::from_str(one.map_or(name, |(name, _)| name)));
                        vals.push(Retained::into_super(Retained::into_super(data)));
                    }
                }
            }

            let key_refs: Vec<&NSString> = keys.iter().map(|k| &**k).collect();
            let val_refs: Vec<&AnyObject> = vals.iter().map(|v| &**v).collect();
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

/// Whether the entry of `uti` is a URI list whole, as a write of several leaves it.
///
/// # Errors
///
/// [`ClipboardError::TooLarge`] past `limits`, before its bytes are copied.
fn holds_a_list(
    pasteboard: &UIPasteboard,
    uti: &str,
    limits: TransferLimits,
) -> Result<bool, ClipboardError> {
    let Some(data) = pasteboard.dataForPasteboardType(&NSString::from_str(uti)) else {
        return Ok(false);
    };
    admit_payload_bytes(data.len() as u64, limits)?;
    Ok(data.to_vec().contains(&b'\n'))
}

/// The files and links `pasteboard` holds as another application copies them, one for each of its
/// items, as a URI list (`text/uri-list`, RFC 2483); `None` where UIKit reads no URL.
///
/// # Errors
///
/// [`ClipboardError::TooLarge`] past `limits`.
fn copied_uris(
    pasteboard: &UIPasteboard,
    limits: TransferLimits,
) -> Result<Option<String>, ClipboardError> {
    // SAFETY: `URLs` is a documented getter on `UIPasteboard`.
    let urls = unsafe { pasteboard.URLs() };
    let mut list = String::new();
    for uri in urls.iter().flatten().filter_map(|url| url.absoluteString()) {
        // Measured before it is copied: a UTF-16 unit is a byte of the list or more.
        admit_payload_bytes((list.len() + uri.length()) as u64, limits)?;
        list.push_str(&uri.to_string());
        list.push_str("\r\n");
        admit_payload_bytes(list.len() as u64, limits)?;
    }
    Ok((!list.is_empty()).then_some(list))
}

impl IOSClipboard {
    /// Create the clipboard handle on the process's pasteboard
    /// thread, which every Apple clipboard of the process shares.
    pub fn new() -> Self {
        Self {
            pasteboard: QueuedClipboard::new(IOSPasteboard {
                expiring: ExpiringRecord::default(),
            }),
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
        ExpiryClearing::AtTime
    }

    fn clear_expired(&self, entry: ExpiredEntry, answer: Resolver<ExpiredClear>) {
        self.pasteboard.clear_expired(entry, answer);
    }

    fn clear_expired_before_exit(&self, within: Duration) -> ExpiredClear {
        self.pasteboard.clear_expired_before_exit(within)
    }
}
