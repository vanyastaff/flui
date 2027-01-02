//! OLE drag and drop, as source and as target (ADR-0312, ADR-0211).
//!
//! `OleTransfer` is the platform's one `DragTransport`. Every window
//! registers a `WindowDropTarget` with
//! `RegisterDragDrop`; a drag over it, from this process or another, mints an
//! offer in the transfer's table, keeps the drag's data object for lazy
//! fetches, and answers the OS's synchronous hover queries from the feedback
//! the target last cached. The data object is released when the target
//! concludes the drop or the drag leaves.
//!
//! What a drag offers is read on the owner thread as it enters, while its
//! source waits in `DoDragDrop` for the answer. What it carries is not: a
//! fetch takes as long as the source likes, so one from an object another
//! thread or process serves runs on a thread of its own (`foreign`) under
//! the places and deadlines of `drag::reads`, and only an object this thread
//! serves itself is fetched as it is asked for. A source may withdraw its data once
//! `Drop` returns, and a source told of a move deletes its own, so `Drop` waits until
//! its target is done with the drop and answers no effect where the target went
//! without the data. It runs messages but the user's input meanwhile, and does not
//! wait where the source said that it serves longer (`IDataObjectAsyncCapability`):
//! that one is told as its operation ends.
//!
//! A window's `Win32DragSource` starts an OS session from the runtime's
//! request. The host calls it at its own outermost quiescent point, which is
//! still inside the window callback that decided the drag; a modal loop run
//! there would hold that window's callbacks for its whole length. So the
//! start only records the request and posts a message to the owner window:
//! `DoDragDrop` runs from that message, which the owner hands to the
//! transport's own hook on its window (`OwnerMessages`), on a fresh turn of
//! the message loop with no window callback in progress, and everything the
//! loop delivers reaches its window as a fresh callback. While it runs, the
//! main loop that waits for wake deadlines and dispatches paints is suspended
//! under OLE's, which dispatches neither while the pointer rests; the owner's
//! pacing of the loop, entered for the session with a thread for its clock
//! (`owner::windows::modal_loop`), has the owner window deliver due deadlines,
//! the posted work and the owner's turn another thread handed over, and
//! paint every invalidated window instead, so every runtime on the thread
//! keeps animating and a second window repaints. The thread sleeps while
//! nothing is due; every COM method here is the platform's code OLE's loop
//! runs directly, so it tells the thread's modal loops it ran, and what
//! another thread hands the owner knocks at them.
//!
//! Reentrancy: user code runs inside `DoDragDrop` (every window callback, and
//! the session's provider when a target fetches), so no `RefCell` borrow or
//! lock is held across a COM call or a dispatch; every value that leaves a
//! borrow (a released data object, a request's hooks) is dropped after it.
//!
//! What crosses OLE is decided in [`crossing`] with no OLE call, so every host
//! compiles and checks it; the COM side around it is Windows' alone.

// This file calls the operating system directly, which has no safe wrapper:
// the workspace lint `unsafe_code = "warn"` is opted out here, at the module
// boundary, rather than for the whole crate (see `lib.rs`); every `unsafe`
// block carries its own `// SAFETY:` comment. Its pure part forbids it.
#![cfg_attr(
    windows,
    expect(unsafe_code, reason = "OLE drag and drop is driven through COM")
)]

#[cfg(windows)]
mod com;
#[cfg(windows)]
mod foreign;
#[cfg(all(windows, test))]
mod tests;

#[cfg(feature = "testing")]
pub(crate) use crossing::foreign_bytes_decode_within_their_size_or_fail_typed;

/// The decidable half of the backend (ADR-0312, ADR-0211): which clipboard
/// format carries each transfer format, how a payload is laid out in its
/// `HGLOBAL`, how `DROPEFFECT` bits map to [`TransferActions`], and when the
/// drop source ends the modal loop. Plain functions over bytes and integers,
/// so every host checks them; the COM objects around them only move bytes in
/// and out of global memory. When that loop asks for frames is the
/// owner's (`owner::modal_pace`).
///
/// [`TransferActions`]: flui_platform::transfer::TransferActions
#[cfg_attr(
    not(any(windows, test)),
    allow(
        dead_code,
        reason = "off Windows only the property a fuzz target holds reaches the pure part"
    )
)]
#[forbid(unsafe_code)]
mod crossing {
    use std::sync::Arc;

    use flui_platform::UnsupportedReason;
    use flui_platform::input::pointer::PointerKind;
    use flui_platform::transfer::drag::IDENTITY_ESSENCE;
    use flui_platform::transfer::{
        Mime, RepresentationDescriptor, TransferActions, TransferError, TransferFormat,
        TransferPayload,
    };

    use crate::clipboard::cf_html;
    use crate::drag::file_drop;

    /// `DROPEFFECT_COPY`.
    pub(super) const EFFECT_COPY: u32 = 1;
    /// `DROPEFFECT_MOVE`.
    pub(super) const EFFECT_MOVE: u32 = 2;
    /// `DROPEFFECT_LINK`.
    pub(super) const EFFECT_LINK: u32 = 4;

    /// The `DROPEFFECT` bits that permit `actions`.
    #[must_use]
    pub(super) fn effect_bits(actions: TransferActions) -> u32 {
        let mut bits = 0;
        if actions.contains(TransferActions::COPY) {
            bits |= EFFECT_COPY;
        }
        if actions.contains(TransferActions::MOVE) {
            bits |= EFFECT_MOVE;
        }
        if actions.contains(TransferActions::LINK) {
            bits |= EFFECT_LINK;
        }
        bits
    }

    /// The actions `DROPEFFECT` bits permit; `DROPEFFECT_SCROLL` and unknown
    /// bits are ignored.
    #[must_use]
    pub(super) fn actions_of(effect: u32) -> TransferActions {
        let mut actions = TransferActions::empty();
        if effect & EFFECT_COPY != 0 {
            actions |= TransferActions::COPY;
        }
        if effect & EFFECT_MOVE != 0 {
            actions |= TransferActions::MOVE;
        }
        if effect & EFFECT_LINK != 0 {
            actions |= TransferActions::LINK;
        }
        actions
    }

    /// The registered name browsers and Office use for PNG images.
    pub(super) const PNG_FORMAT_NAME: &str = "PNG";

    /// The clipboard format one representation travels as.
    #[derive(Debug, Clone, PartialEq, Eq, Hash)]
    pub(super) enum NativeFormat {
        /// `CF_UNICODETEXT`: UTF-16 with a terminating NUL.
        UnicodeText,
        /// CF_HTML: UTF-8 markup behind its offset header.
        Html,
        /// `CF_HDROP`: a `DROPFILES` header and wide paths.
        FileDrop,
        /// A format registered by name: a MIME type, [`PNG_FORMAT_NAME`] or
        /// FLUI's identity format, whose bytes are the payload itself.
        Named(String),
    }

    /// The clipboard format `format` travels as. The session identity travels
    /// under its bare media type, [`IDENTITY_ESSENCE`]: Win32 cannot register a
    /// format per session, so the identity's parameters ride in the data.
    #[must_use]
    pub(super) fn native_format(format: &TransferFormat) -> NativeFormat {
        match format {
            TransferFormat::Text => NativeFormat::UnicodeText,
            TransferFormat::Html => NativeFormat::Html,
            TransferFormat::UriList => NativeFormat::FileDrop,
            TransferFormat::Image { mime } if mime.as_str() == "image/png" => {
                NativeFormat::Named(PNG_FORMAT_NAME.to_owned())
            }
            TransferFormat::Custom { mime } if is_identity(mime.as_str()) => {
                NativeFormat::Named(IDENTITY_ESSENCE.to_owned())
            }
            TransferFormat::Image { mime } | TransferFormat::Custom { mime } => {
                NativeFormat::Named(mime.as_str().to_owned())
            }
        }
    }

    /// Whether `mime` names FLUI's private session identity.
    fn is_identity(mime: &str) -> bool {
        mime.split(';').next() == Some(IDENTITY_ESSENCE)
    }

    /// The transfer format a foreign clipboard format reads as, or `None` for a
    /// format FLUI does not announce (`CF_TEXT` beside `CF_UNICODETEXT`, shell
    /// formats, names that are not media types) or for the identity format,
    /// which [`identity_descriptor`] reads.
    #[must_use]
    pub(super) fn transfer_format(native: &NativeFormat) -> Option<TransferFormat> {
        match native {
            NativeFormat::UnicodeText => Some(TransferFormat::Text),
            NativeFormat::Html => Some(TransferFormat::Html),
            NativeFormat::FileDrop => Some(TransferFormat::UriList),
            NativeFormat::Named(name) if name == PNG_FORMAT_NAME => Some(TransferFormat::Image {
                mime: Mime::new("image/png"),
            }),
            NativeFormat::Named(name) if is_identity(name) => None,
            NativeFormat::Named(name) => {
                let essence = name.split(';').next().unwrap_or_default();
                let (kind, subtype) = essence.split_once('/')?;
                let token = |part: &str| {
                    !part.is_empty()
                        && part.bytes().all(|byte| {
                            byte.is_ascii_alphanumeric() || b"!#$&-^_.+".contains(&byte)
                        })
                };
                if !token(kind) || !token(subtype) {
                    return None;
                }
                let mime = Mime::new(name);
                Some(if kind.eq_ignore_ascii_case("image") {
                    TransferFormat::Image { mime }
                } else {
                    TransferFormat::Custom { mime }
                })
            }
        }
    }

    /// The identity descriptor the identity format's bytes carry, when they are
    /// the full media type of a FLUI session identity; anything else reads as a
    /// foreign drag.
    #[must_use]
    pub(super) fn identity_descriptor(bytes: &[u8]) -> Option<RepresentationDescriptor> {
        let text = std::str::from_utf8(bytes).ok()?.trim_end_matches('\0');
        is_identity(text).then(|| RepresentationDescriptor {
            format: TransferFormat::Custom {
                mime: Mime::new(text),
            },
            declared_len: Some(0),
        })
    }

    /// What a foreign data object offers, in its own order: one descriptor per
    /// transfer format (the first clipboard format reading as it wins), with the
    /// clipboard format to fetch it by, then the identity when it carries one.
    #[must_use]
    pub(super) fn offer_representations(
        formats: impl IntoIterator<Item = NativeFormat>,
        identity: Option<RepresentationDescriptor>,
    ) -> Vec<(NativeFormat, RepresentationDescriptor)> {
        let mut offered: Vec<(NativeFormat, RepresentationDescriptor)> = Vec::new();
        for native in formats {
            let Some(format) = transfer_format(&native) else {
                continue;
            };
            if offered
                .iter()
                .any(|(_, descriptor)| descriptor.format == format)
            {
                continue;
            }
            offered.push((
                native,
                RepresentationDescriptor {
                    format,
                    declared_len: None,
                },
            ));
        }
        if let Some(identity) = identity {
            offered.push((NativeFormat::Named(IDENTITY_ESSENCE.to_owned()), identity));
        }
        offered
    }

    /// The bytes `payload` is served as in `native`, or `None` when the payload
    /// does not fit the format (a URI list with no local path in `CF_HDROP`).
    #[must_use]
    pub(super) fn encode(native: &NativeFormat, payload: &TransferPayload) -> Option<Vec<u8>> {
        match (native, payload) {
            (NativeFormat::UnicodeText, TransferPayload::Text(text)) => Some(encode_text(text)),
            (NativeFormat::Html, TransferPayload::Html(markup)) => Some(cf_html::encode(markup)),
            (NativeFormat::FileDrop, payload) => file_drop::encode(payload),
            (NativeFormat::Named(_), TransferPayload::Custom { bytes, .. }) => Some(bytes.to_vec()),
            _ => None,
        }
    }

    /// The payload `bytes`, fetched in `native`, carry for `format`.
    ///
    /// # Errors
    ///
    /// [`TransferError::Decode`] when the bytes are not well-formed for the
    /// clipboard format.
    pub(super) fn decode(
        native: &NativeFormat,
        format: &TransferFormat,
        bytes: &[u8],
    ) -> Result<TransferPayload, TransferError> {
        let failed = || TransferError::Decode {
            format: format.clone(),
        };
        match (native, format) {
            (NativeFormat::UnicodeText, _) => decode_text(bytes).map(TransferPayload::Text),
            (NativeFormat::Html, _) => cf_html::decode(bytes)
                .map(|markup| TransferPayload::Html(markup.to_owned()))
                .ok_or(()),
            (NativeFormat::FileDrop, _) => file_drop::decode(bytes).ok_or(()),
            // The identity is read from the descriptor; its payload is empty, as
            // the source runtime serves it.
            (NativeFormat::Named(name), _) if is_identity(name) => Ok(TransferPayload::Custom {
                mime: Mime::new(IDENTITY_ESSENCE),
                bytes: Arc::from(Vec::new()),
            }),
            (NativeFormat::Named(_), TransferFormat::Image { mime }) => {
                Ok(TransferPayload::Custom {
                    mime: mime.clone(),
                    bytes: Arc::from(bytes),
                })
            }
            (NativeFormat::Named(_), TransferFormat::Custom { mime }) => {
                Ok(TransferPayload::Custom {
                    mime: Mime::new(mime.as_str().split(';').next().unwrap_or_default()),
                    bytes: Arc::from(bytes),
                })
            }
            (NativeFormat::Named(_), _) => Err(()),
        }
        .map_err(|()| failed())
    }

    /// `CF_UNICODETEXT`: UTF-16LE with a terminating NUL.
    #[must_use]
    pub(super) fn encode_text(text: &str) -> Vec<u8> {
        text.encode_utf16()
            .chain(std::iter::once(0))
            .flat_map(u16::to_le_bytes)
            .collect()
    }

    fn utf16_units(bytes: &[u8]) -> impl Iterator<Item = u16> + '_ {
        bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
    }

    /// `CF_UNICODETEXT` up to its first NUL, or the whole allocation without
    /// one (another process may omit it; the allocation bounds the read).
    fn decode_text(bytes: &[u8]) -> Result<String, ()> {
        let units: Vec<u16> = utf16_units(bytes).take_while(|unit| *unit != 0).collect();
        String::from_utf16(&units).map_err(|_| ())
    }

    /// `MK_LBUTTON`, `MK_RBUTTON`, `MK_MBUTTON`, `MK_XBUTTON1` and `MK_XBUTTON2`.
    pub(super) const MOUSE_BUTTONS: u32 = 0x01 | 0x02 | 0x10 | 0x20 | 0x40;

    /// What the drop source tells the OLE loop (`IDropSource::QueryContinueDrag`).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum DragContinuation {
        /// Keep dragging (`S_OK`).
        Continue,
        /// Drop on the target under the pointer (`DRAGDROP_S_DROP`).
        Drop,
        /// End without a drop (`DRAGDROP_S_CANCEL`).
        Cancel,
    }

    /// Whether a drag that began with the mouse buttons `held_at_start` goes on,
    /// given Escape and the key state `keys` (`MK_*` bits): Escape cancels;
    /// releasing the buttons that began it drops; pressing another button
    /// cancels, as Windows' own sources do. A drag no button began cannot be
    /// released, so it is cancelled rather than dropped wherever the cursor is.
    #[must_use]
    pub(super) const fn continue_drag(
        escape: bool,
        keys: u32,
        held_at_start: u32,
    ) -> DragContinuation {
        let began = held_at_start & MOUSE_BUTTONS;
        let held = keys & MOUSE_BUTTONS;
        if escape || began == 0 || held & !began != 0 {
            DragContinuation::Cancel
        } else if held & began == 0 {
            DragContinuation::Drop
        } else {
            DragContinuation::Continue
        }
    }

    /// The mouse buttons (`MK_*`) whose release ends an OS session `DoDragDrop`
    /// would run for a drag of a `kind` contact, given the buttons `held` in the
    /// thread's input state as it starts; why not when OLE's loop cannot carry
    /// it.
    ///
    /// That loop follows the mouse alone. A pen or touch contact a window takes
    /// as `WM_POINTER` without `DefWindowProc` is never promoted to mouse input,
    /// so it sets no mouse button in the key state the loop reads; with no button
    /// held the loop could neither follow the contact nor see it lift, and the
    /// drag stays in its window instead (ADR-0211 §11). A pen or touch contact
    /// is never carried, on any Windows device: `NotOnThisPlatform` for that
    /// contact, while a mouse drag is still taken. A mouse whose buttons are
    /// already up is `Unavailable`: the next press may start one.
    pub(super) fn os_loop_buttons(
        kind: Option<PointerKind>,
        held: u32,
    ) -> Result<u32, UnsupportedReason> {
        if matches!(kind, Some(PointerKind::Touch | PointerKind::Pen { .. })) {
            return Err(UnsupportedReason::NotOnThisPlatform);
        }
        Some(held & MOUSE_BUTTONS)
            .filter(|buttons| *buttons != 0)
            .ok_or(UnsupportedReason::Unavailable)
    }

    /// What a fuzz target and the property tests hold of bytes another
    /// process put in a clipboard format: in each format they decode to a
    /// payload or to `TransferError::Decode`, without a panic, and the
    /// payload is no larger than those bytes make. UTF-16 grows by at most
    /// half again as it becomes UTF-8, a file list by the percent escapes of
    /// its URIs, everything else not at all.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn foreign_bytes_decode_within_their_size_or_fail_typed(bytes: &[u8]) {
        let formats = [
            (NativeFormat::UnicodeText, TransferFormat::Text),
            (NativeFormat::Html, TransferFormat::Html),
            (NativeFormat::FileDrop, TransferFormat::UriList),
            (
                NativeFormat::Named("image/png".to_owned()),
                TransferFormat::Image {
                    mime: Mime::new("image/png"),
                },
            ),
            (
                NativeFormat::Named("application/x-test".to_owned()),
                TransferFormat::Custom {
                    mime: Mime::new("application/x-test"),
                },
            ),
        ];
        for (native, format) in formats {
            match decode(&native, &format, bytes) {
                Ok(TransferPayload::Text(text)) => {
                    assert!(text.len() <= bytes.len() / 2 * 3, "{native:?} {bytes:?}");
                }
                Ok(TransferPayload::Html(markup)) => {
                    assert!(markup.len() <= bytes.len(), "{native:?} {bytes:?}");
                }
                Ok(TransferPayload::Custom { bytes: made, .. }) => {
                    let grown = if native == NativeFormat::FileDrop {
                        12 * bytes.len() + 64
                    } else {
                        bytes.len()
                    };
                    assert!(made.len() <= grown, "{native:?} {bytes:?}");
                }
                Err(error) => {
                    assert!(
                        matches!(error, TransferError::Decode { .. }),
                        "{native:?} {error:?}"
                    );
                }
            }
        }
        let _ = identity_descriptor(bytes);
    }

    #[cfg(test)]
    mod tests;
}

// The COM side, on Windows alone.

#[cfg(windows)]
use std::{
    cell::{Cell, OnceCell, RefCell},
    rc::Rc,
    sync::Arc,
};

#[cfg(windows)]
use rustc_hash::FxHashMap;

#[cfg(windows)]
use flui_foundation::DataTransferId;
#[cfg(windows)]
use flui_platform::{
    Unsupported, UnsupportedReason,
    input::pointer::PointerKind,
    transfer::drag::{
        DragError, OsDragEnd, OsDragParts, OsDragRequest, OsDragStart, PlatformDragSource,
    },
    transfer::{
        DataTransferOffer, DragTransport, DropConclusion, DropFeedback, RepresentationDescriptor,
        RepresentationIndex, TransferError, TransferLimits, TransferPayload, TransferRequest,
    },
};
#[cfg(windows)]
use windows::Win32::{
    Foundation::{
        DRAGDROP_S_DROP, DV_E_FORMATETC, GlobalFree, HGLOBAL, HWND, LPARAM, LRESULT, S_FALSE,
        WPARAM,
    },
    System::{
        Com::{
            DVASPECT_CONTENT, FORMATETC, IDataObject, IStream, STATFLAG_NONAME, STATSTG, STGMEDIUM,
            STREAM_SEEK_SET, TYMED_HGLOBAL, TYMED_ISTREAM,
        },
        DataExchange::{GetClipboardFormatNameW, RegisterClipboardFormatW},
        Memory::{GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
        Ole::{
            CF_HDROP, CF_UNICODETEXT, DROPEFFECT, DROPEFFECT_NONE, DoDragDrop, IDropTarget,
            RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop,
        },
    },
    UI::{Input::KeyboardAndMouse::GetKeyState, WindowsAndMessaging::WM_NCDESTROY},
};
#[cfg(windows)]
use windows_core::{ComObject, HSTRING};

#[cfg(windows)]
use crate::{
    clipboard::cf_html,
    drag::offers::OfferTable,
    owner::panic_boundary::contain_owner_callback,
    owner::windows::com_apartment::ComApartment,
    owner::windows::control::{OwnerMessages, OwnerPost, OwnerWindow},
    owner::windows::modal_loop::{ModalPacing, PaceClock, PacerThread},
    owner::windows::{
        CreatedWindow, DropTarget, HostDrag, WindowMessages, WindowRef, WindowStep, WindowTable,
    },
};
#[cfg(windows)]
use crossing::{
    NativeFormat, actions_of, decode, effect_bits, offer_representations, os_loop_buttons,
};

#[cfg(windows)]
use com::WindowDropTarget;
#[cfg(windows)]
use foreign::{ForeignObject, ForeignReads, ObjectRead};

/// Posted to the owner window: run the session [`OleTransfer::start`] recorded.
#[cfg(windows)]
const START_DRAG: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 21;

/// Sent to the owner window: wait for the source of the drop
/// [`OleTransfer::await_settled`] recorded.
#[cfg(windows)]
const AWAIT_DROP: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 24;

/// The offers minted for drags over this platform's windows.
#[derive(Default)]
#[cfg(windows)]
struct Offers {
    table: OfferTable,
    /// The answer each live offer's target last cached.
    feedback: FxHashMap<DataTransferId, DropFeedback>,
}

/// One live offer's OS side: the drag's data object and the clipboard format
/// behind each representation.
#[cfg(windows)]
struct OpenOffer {
    object: OfferObject,
    formats: Vec<NativeFormat>,
    representations: Arc<[RepresentationDescriptor]>,
    /// What became of its drop, once the target is done with it.
    conclusion: Rc<Cell<Option<DropConclusion>>>,
}

/// The data object of a drag, by who serves it.
#[cfg(windows)]
#[derive(Clone)]
enum OfferObject {
    /// This thread, which answers a fetch as it asks: FLUI's own drag, or an
    /// object that serves any thread.
    Here(IDataObject),
    /// Another thread, of another application as a rule, which answers when it
    /// likes: read on threads of their own.
    Elsewhere(Arc<ForeignObject>),
}

#[cfg(windows)]
impl OfferObject {
    fn of(object: IDataObject) -> Self {
        if !foreign::is_foreign(&object) {
            return Self::Here(object);
        }
        match ForeignObject::try_new(&object) {
            Ok(foreign) => Self::Elsewhere(Arc::new(foreign)),
            Err(error) => {
                tracing::warn!(%error, "a drag's data is read on the owner thread: its object cannot be shared");
                Self::Here(object)
            }
        }
    }
}

/// Keeps the drag's source window marked as mid-drag until the session ends or
/// is dropped before starting, then re-settles any covering that arrived while
/// the drag held the window seen.
#[cfg(windows)]
struct SourceDragHold(WindowRef);

#[cfg(windows)]
impl SourceDragHold {
    fn enter(window: WindowRef) -> Self {
        let _ = window.with_context("drag start", |ctx| ctx.in_ole_drag.set(true));
        Self(window)
    }
}

#[cfg(windows)]
impl Drop for SourceDragHold {
    fn drop(&mut self) {
        let hwnd = self.0.hwnd();
        let _ = self.0.with_context("drag end", |ctx| {
            ctx.in_ole_drag.set(false);
            ctx.settle_deferred_covering(hwnd);
        });
    }
}

/// A session [`OleTransfer::start`] accepted, and the mouse buttons (`MK_*`)
/// held as it was accepted, whose release drops it.
#[cfg(windows)]
struct PendingStart {
    request: OsDragRequest,
    began: u32,
    hold: SourceDragHold,
}

/// What only the owner thread touches: COM objects and the session's hooks.
#[derive(Default)]
#[cfg(windows)]
struct OwnerDrag {
    open: RefCell<FxHashMap<DataTransferId, OpenOffer>>,
    /// A session [`OleTransfer::start`] accepted whose `DoDragDrop` has not run.
    pending: RefCell<Option<PendingStart>>,
    /// The drop whose source the owner window waits for, and no session starts
    /// meanwhile: its loop would keep that source for as long as the user drags.
    dropping: Cell<Option<DataTransferId>>,
    /// Whether `DoDragDrop` is running.
    running: Cell<bool>,
}

#[cfg(windows)]
impl OwnerDrag {
    /// Tell the accepted session whose `DoDragDrop` has not run that it was
    /// cancelled: the owner window is going, so its start message never
    /// runs.
    fn cancel_pending(&self) {
        let pending = self.pending.borrow_mut().take();
        if let Some(PendingStart { request, .. }) = pending {
            cancel_unstarted(request);
        }
    }
}

#[cfg(windows)]
impl Drop for OwnerDrag {
    fn drop(&mut self) {
        // The owner window cancels its session as it is destroyed; this is
        // the session's end when that window never was.
        self.cancel_pending();
    }
}

/// End a session that never started: it is told `Cancelled`, then its
/// provider goes. Both are user code, each contained, after a failure too
/// (ADR-0281).
#[cfg(windows)]
fn cancel_unstarted(request: OsDragRequest) {
    let OsDragParts {
        provider, on_end, ..
    } = request.into_parts();
    contain_owner_callback(|| on_end(OsDragEnd::Cancelled));
    contain_owner_callback(|| drop(provider));
}

/// The source of a drop that has not returned to it yet. As this goes, however the
/// drop ends, the source has either said that it serves on or takes its data back
/// ([`ForeignObject::drop_returns`]).
#[cfg(windows)]
struct WaitingSource {
    /// What became of the drop, once its target is done with it.
    conclusion: Rc<Cell<Option<DropConclusion>>>,
    /// Its object, where another thread serves it.
    object: Option<Arc<ForeignObject>>,
    /// Why it was not asked to serve on, logged once the target knows of the drop.
    unasked: Option<std::io::Error>,
}

#[cfg(windows)]
impl WaitingSource {
    /// What a drop with `effect`, which returns now, tells the source: that effect
    /// where the target has the data, or where the source serves on and is told as
    /// its operation ends. A source told of a move deletes its own, so any other
    /// drop did nothing.
    fn answer(self, effect: DROPEFFECT) -> DROPEFFECT {
        let outlives = self.object.as_ref().is_some_and(|object| {
            object.drop_returns();
            object.outlives_drag()
        });
        match self.conclusion.get() {
            Some(DropConclusion::Taken) => effect,
            None if outlives => effect,
            Some(DropConclusion::Failed) | None => DROPEFFECT_NONE,
        }
    }
}

#[cfg(windows)]
impl Drop for WaitingSource {
    fn drop(&mut self) {
        if let Some(object) = &self.object {
            object.drop_returns();
        }
    }
}

/// The platform's OLE drag-and-drop transport (see the module doc).
#[cfg(windows)]
pub struct OleTransfer {
    offers: RefCell<Offers>,
    owner: OwnerDrag,
    /// The reads of the offers another thread serves.
    foreign: ForeignReads,
    /// Where a session's start is posted: the owner window, once it exists.
    owner_window: OnceCell<OwnerPost>,
}

#[cfg(windows)]
impl std::fmt::Debug for OleTransfer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OleTransfer").finish_non_exhaustive()
    }
}

#[cfg(windows)]
impl OleTransfer {
    /// The transport of a platform built on the calling thread.
    pub(crate) fn new() -> Rc<Self> {
        Rc::new(Self {
            offers: RefCell::new(Offers::default()),
            owner: OwnerDrag::default(),
            foreign: ForeignReads::new(),
            owner_window: OnceCell::new(),
        })
    }

    /// The owner window is being destroyed: the session it was to start is
    /// cancelled now, on the owner thread, rather than whenever the last
    /// holder of this transport lets it go.
    fn cancel_pending(&self) {
        self.owner.cancel_pending();
    }

    /// Whether `DoDragDrop` is running on this thread, read by a test.
    #[cfg(test)]
    fn is_running(&self) -> bool {
        self.owner.running.get()
    }

    /// Mint an offer for a drag entering a window, keeping its data object.
    fn open_offer(
        &self,
        object: IDataObject,
        offered: Vec<(NativeFormat, RepresentationDescriptor)>,
    ) -> DataTransferOffer {
        let (formats, representations): (Vec<_>, Vec<_>) = offered.into_iter().unzip();
        let representations: Arc<[RepresentationDescriptor]> = Arc::from(representations);
        let id = {
            let mut offers = self.offers.borrow_mut();
            let id = offers.table.mint(Arc::clone(&representations));
            offers.feedback.insert(id, DropFeedback::default());
            id
        };
        let replaced = self.owner.open.borrow_mut().insert(
            id,
            OpenOffer {
                object: OfferObject::of(object),
                formats,
                representations: Arc::clone(&representations),
                conclusion: Rc::default(),
            },
        );
        drop(replaced);
        DataTransferOffer::new(id, representations)
    }

    /// The answer the target of `id` last cached.
    fn feedback(&self, id: DataTransferId) -> DropFeedback {
        self.offers
            .borrow()
            .feedback
            .get(&id)
            .copied()
            .unwrap_or_default()
    }

    /// Whether `id` is still a live offer (not yet retired by leave or conclude_drop).
    fn is_live(&self, id: DataTransferId) -> bool {
        self.owner.open.borrow().contains_key(&id)
    }

    /// Retire `id` and release its data object.
    fn close_offer(&self, id: DataTransferId) {
        {
            let mut offers = self.offers.borrow_mut();
            let _ = offers.table.retire(id);
            offers.feedback.remove(&id);
        }
        let released = self.owner.open.borrow_mut().remove(&id);
        // Answering its requests runs their wakers, and releasing the last
        // reference to a data object of this process its provider's
        // destructor: no borrow is held here.
        self.foreign.retire(id);
        drop(released);
    }

    /// The data object of the live offer `id`, where another thread serves it.
    fn foreign_object(&self, id: DataTransferId) -> Option<Arc<ForeignObject>> {
        match &self.owner.open.borrow().get(&id)?.object {
            OfferObject::Elsewhere(object) => Some(Arc::clone(object)),
            OfferObject::Here(_) => None,
        }
    }

    /// `id` drops with `effect`, which its target is about to be told: its
    /// source, which takes the data back once this drop returns, is asked to
    /// keep serving until the target is done with it, or until
    /// [`Self::settle_drop`] lets the drop return. Nothing to ask for an
    /// object this thread serves.
    fn begin_drop(&self, id: DataTransferId, effect: DROPEFFECT) -> WaitingSource {
        let open = self.owner.open.borrow();
        let conclusion = open.get(&id).map(|offer| Rc::clone(&offer.conclusion));
        drop(open);
        let object = self.foreign_object(id);
        let asked = object.as_ref().map_or(Ok(()), |object| {
            self.foreign.start_operation(object, effect)
        });
        WaitingSource {
            conclusion: conclusion.unwrap_or_default(),
            object,
            unasked: asked.err(),
        }
    }

    /// The target was told of the drop [`Self::begin_drop`] began, for `effect`: wait
    /// until it may return to its source, and answer what it tells the source. The
    /// wait runs the thread's messages, so the caller holds no borrow.
    fn settle_drop(
        &self,
        id: DataTransferId,
        mut source: WaitingSource,
        effect: DROPEFFECT,
    ) -> DROPEFFECT {
        if let Some(error) = source.unasked.take() {
            tracing::warn!(%error, "a drop's source is not asked to outlive its drag: no thread");
        }
        if !self.is_settled(id) {
            self.await_settled(id);
        }
        source.answer(effect)
    }

    /// Wait until the drop of `id` may return to its source.
    fn await_settled(&self, id: DataTransferId) {
        // From the owner window, whose pacing keeps the application's frames
        // and deadlines running meanwhile; with it gone the platform is
        // closing and nobody reads the drop.
        let Some(owner) = self.owner_window.get() else {
            return;
        };
        // A drop may come while an earlier one waits.
        let earlier = self.owner.dropping.replace(Some(id));
        owner.send(AWAIT_DROP);
        self.owner.dropping.set(earlier);
        // A session accepted meanwhile waited for this.
        let waits = earlier.is_none() && self.owner.pending.borrow().is_some();
        if waits && !self.post_start() {
            self.owner.cancel_pending();
        }
    }

    /// Whether the drop of `id` may return to its source: its target is done with it,
    /// or the source serves past its drag.
    fn is_settled(&self, id: DataTransferId) -> bool {
        let open = self.owner.open.borrow();
        open.get(&id).is_none_or(|offer| match &offer.object {
            OfferObject::Elsewhere(object) => object.outlives_drag(),
            OfferObject::Here(_) => false,
        })
    }

    /// Wait for the drop [`Self::await_settled`] recorded, from the owner
    /// window's [`AWAIT_DROP`].
    fn await_drop(&self, owner_window: &OwnerWindow) {
        let Some(id) = self.owner.dropping.get() else {
            return;
        };
        let _paced = PacedSession::enter(owner_window.modal_pacing(), owner_window.hwnd());
        self.foreign.wait(|| self.is_settled(id));
    }

    /// Accept a session of a `kind` contact and post its start to the owner
    /// window.
    fn start(
        &self,
        window: WindowRef,
        request: OsDragRequest,
        kind: Option<PointerKind>,
    ) -> Result<(), DragError> {
        let not_now = DragError::from(Unsupported::new(UnsupportedReason::Unavailable));
        if self.owner.running.get() || self.owner.pending.borrow().is_some() {
            // One OS session at a time, as the OS runs one modal loop.
            return Err(not_now);
        }
        // OLE's loop follows the mouse alone: a drag no mouse button holds
        // stays in its window rather than starting a session that cancels at
        // its first question (ADR-0211 §11).
        let began = os_loop_buttons(kind, mouse_buttons_held())
            .map_err(|reason| DragError::from(Unsupported::new(reason)))?;
        *self.owner.pending.borrow_mut() = Some(PendingStart {
            request,
            began,
            hold: SourceDragHold::enter(window),
        });
        if self.post_start() {
            Ok(())
        } else {
            let refused = self.owner.pending.borrow_mut().take();
            drop(refused);
            Err(not_now)
        }
    }

    fn post_start(&self) -> bool {
        self.owner_window
            .get()
            .is_some_and(|owner| owner.post(START_DRAG))
    }

    /// Run the accepted session's `DoDragDrop`, from the owner window's
    /// [`START_DRAG`] message, and tell the session how it ended.
    fn run_pending(&self, owner_window: &OwnerWindow) {
        if self.owner.running.get() || self.owner.dropping.get().is_some() {
            return;
        }
        let Some(PendingStart {
            request,
            began,
            hold,
        }) = self.owner.pending.borrow_mut().take()
        else {
            return;
        };
        // The buttons held at the start: a release since then drops the
        // session where the pointer is, at OLE's first question.
        let source = com::DropSource::new(began);
        Self::run_session_with_hold(
            &self.owner,
            owner_window.hwnd(),
            owner_window.modal_pacing(),
            request,
            source.into(),
            Some(hold),
        );
    }

    /// Run `request`'s modal loop with `drop_source` deciding when it ends,
    /// its frames paced by `pacing`, the owner window's.
    #[cfg(test)]
    fn run_session(
        owner: &OwnerDrag,
        owner_window: HWND,
        pacing: Option<Rc<ModalPacing>>,
        request: OsDragRequest,
        drop_source: windows::Win32::System::Ole::IDropSource,
    ) {
        Self::run_session_with_hold(owner, owner_window, pacing, request, drop_source, None);
    }

    fn run_session_with_hold(
        owner: &OwnerDrag,
        owner_window: HWND,
        pacing: Option<Rc<ModalPacing>>,
        request: OsDragRequest,
        drop_source: windows::Win32::System::Ole::IDropSource,
        hold: Option<SourceDragHold>,
    ) {
        let OsDragParts {
            terms,
            provider,
            on_end,
            ..
        } = request.into_parts();
        let allowed = terms.allowed();
        let data: IDataObject = com::SourceData::new(&terms, provider).into();
        owner.running.set(true);
        let running = RunningSession(owner);
        let paced = PacedSession::enter(pacing, owner_window);
        let mut effect = DROPEFFECT_NONE;
        // SAFETY: both interfaces are live objects of this apartment, held
        // across the call; `effect` is a live local the call writes once.
        // `DoDragDrop` runs this thread's modal loop and returns on its end.
        let result = unsafe {
            DoDragDrop(
                &data,
                &drop_source,
                DROPEFFECT(effect_bits(allowed)),
                &raw mut effect,
            )
        };
        drop(running);
        drop(paced);
        drop(hold);
        let action = actions_of(effect.0) & allowed;
        let end = if result == DRAGDROP_S_DROP && !action.is_empty() {
            OsDragEnd::Dropped(action)
        } else {
            if result.is_err() {
                contain_owner_callback(|| {
                    tracing::warn!(error = %windows_core::Error::from(result), "DoDragDrop failed");
                });
            }
            OsDragEnd::Cancelled
        };
        // A target in this process may still hold the data object: the
        // provider goes with its last reference. Contain drops so `on_end`
        // is always delivered even if a drop or subscriber panics.
        contain_owner_callback(|| {
            drop(drop_source);
            drop(data);
        });
        contain_owner_callback(|| on_end(end));
    }
}

/// Clears the running flag however the session ends.
#[cfg(windows)]
struct RunningSession<'a>(&'a OwnerDrag);

#[cfg(windows)]
impl Drop for RunningSession<'_> {
    fn drop(&mut self) {
        self.0.running.set(false);
    }
}

/// The owner window's pacing of OLE's loop, entered for one session: OLE's
/// loop dispatches no timer and no posted message while the pointer rests,
/// so the pacing's clock is a thread that sends the owner window its delivery
/// message, and the session's end exits it.
#[cfg(windows)]
struct PacedSession(Option<Rc<ModalPacing>>);

#[cfg(windows)]
impl PacedSession {
    fn enter(pacing: Option<Rc<ModalPacing>>, owner_window: HWND) -> Self {
        if let Some(pacing) = &pacing {
            let wake = pacing.loops().wake().clone();
            pacing.enter(|| PacerThread::start(owner_window, &wake).map(PaceClock::Thread));
        }
        Self(pacing)
    }
}

#[cfg(windows)]
impl Drop for PacedSession {
    fn drop(&mut self) {
        if let Some(pacing) = &self.0 {
            pacing.exit();
        }
    }
}

/// Drag and drop's part of the owner window: a session runs from its
/// [`START_DRAG`], and a session that has not started is cancelled as it is
/// destroyed.
#[cfg(windows)]
impl OwnerMessages for OleTransfer {
    fn attach(&self, owner: OwnerPost) {
        let _ = self.owner_window.set(owner);
    }

    fn message(&self, owner: &OwnerWindow, message: u32) -> Option<LRESULT> {
        match message {
            START_DRAG => self.run_pending(owner),
            AWAIT_DROP => self.await_drop(owner),
            _ => return None,
        }
        Some(LRESULT(0))
    }

    fn destroyed(&self) {
        self.cancel_pending();
    }
}

/// What a window asks of the transport: its drag source, and its drop target.
#[cfg(windows)]
impl HostDrag for OleTransfer {
    fn drag_source(self: Rc<Self>, window: WindowRef) -> Rc<dyn PlatformDragSource> {
        Win32DragSource::new(self, window)
    }

    fn register_target(self: Rc<Self>, window: &CreatedWindow) -> Option<Box<dyn DropTarget>> {
        let target = WindowDropTarget::new(window, self);
        register(window.hwnd, target, Rc::clone(&window.apartment))
    }
}

/// Register `target` with OLE for `hwnd`, a window or a popup of one.
#[cfg(windows)]
fn register(
    hwnd: HWND,
    target: WindowDropTarget,
    apartment: Rc<ComApartment>,
) -> Option<Box<dyn DropTarget>> {
    let target = ComObject::new(target);
    let interface: IDropTarget = target.to_interface();
    // SAFETY: `hwnd` is a live window this thread just created, in the OLE apartment the platform
    // entered on it; OLE keeps its own reference to `interface` until `RevokeDragDrop`.
    if let Err(error) = unsafe { RegisterDragDrop(hwnd, &interface) } {
        tracing::warn!(%error, "the window takes no drags: RegisterDragDrop failed");
        return None;
    }
    Some(Box::new(RegisteredTarget {
        hwnd,
        target,
        apartment,
    }))
}

/// One window's drop target as OLE holds it, until the window's class
/// revokes it.
#[cfg(windows)]
struct RegisteredTarget {
    /// The window, or the popup of one, it is registered for.
    hwnd: HWND,
    target: ComObject<WindowDropTarget>,
    /// The OLE apartment the registration lives in, kept entered until the
    /// target is revoked and dropped: `RevokeDragDrop` after
    /// `OleUninitialize` would reach an OLE that is gone.
    apartment: Rc<ComApartment>,
}

#[cfg(windows)]
impl DropTarget for RegisteredTarget {
    fn revoke(&self) {
        #[cfg(test)]
        testing::REVOKED_IN_APARTMENT.set(Some(
            crate::owner::windows::com_apartment::thread_in_apartment(),
        ));
        // SAFETY: the window is live until its destruction ends, on its
        // thread, inside the OLE apartment `apartment` keeps entered; the
        // registration being revoked is the one `register` made.
        if let Err(error) = unsafe { RevokeDragDrop(self.hwnd) } {
            tracing::debug!(%error, "RevokeDragDrop failed");
        }
        self.target.revoke();
    }

    fn for_popup(&self, popup: HWND) -> Option<Box<dyn DropTarget>> {
        register(popup, self.target.beside()?, Rc::clone(&self.apartment))
    }

    #[cfg(test)]
    fn interface(&self) -> IDropTarget {
        self.target.to_interface()
    }

    #[cfg(test)]
    fn scale(&self) -> flui_foundation::geometry::DevicePixelRatio {
        self.target.scale()
    }
}

#[cfg(windows)]
impl DragTransport for OleTransfer {
    fn request(
        &self,
        id: DataTransferId,
        representation: RepresentationIndex,
        limits: TransferLimits,
    ) -> TransferRequest {
        let found = {
            let open = self.owner.open.borrow();
            open.get(&id).map(|offer| {
                let index = usize::from(representation.0);
                (
                    offer.object.clone(),
                    offer.formats.get(index).cloned(),
                    offer.representations.get(index).cloned(),
                )
            })
        };
        let Some((object, native, descriptor)) = found else {
            return TransferRequest::ready(Err(TransferError::StaleOffer(id)));
        };
        let (Some(native), Some(descriptor)) = (native, descriptor) else {
            return TransferRequest::ready(Err(TransferError::UnknownRepresentation {
                id,
                index: representation,
            }));
        };
        if let Some(declared) = descriptor.declared_len
            && let Err(error) = limits.enforce(declared)
        {
            return TransferRequest::ready(Err(error));
        }
        match object {
            // No borrow is held: a data object of this process serves the
            // fetch from its provider, which is user code.
            OfferObject::Here(object) => TransferRequest::ready(
                fetch(&object, &native, limits)
                    .and_then(|bytes| decoded(&native, &descriptor, limits, &bytes)),
            ),
            OfferObject::Elsewhere(object) => self.foreign.request(
                id,
                ObjectRead {
                    object,
                    native,
                    descriptor,
                    limits,
                },
            ),
        }
    }

    fn update_drop_feedback(&self, id: DataTransferId, feedback: DropFeedback) {
        if let Some(cached) = self.offers.borrow_mut().feedback.get_mut(&id) {
            *cached = feedback;
        }
    }

    fn conclude_drop(&self, id: DataTransferId, conclusion: DropConclusion) {
        if let Some(offer) = self.owner.open.borrow().get(&id) {
            offer.conclusion.set(Some(conclusion));
            if let OfferObject::Elsewhere(object) = &offer.object {
                object.conclude(conclusion);
            }
        }
        self.close_offer(id);
        self.foreign.look_again();
    }
}

/// The drag source a Win32 window offers: the platform's one transport.
#[cfg(windows)]
struct Win32DragSource {
    transfer: Rc<OleTransfer>,
    /// The window, reached only on its owner thread and only while its
    /// handle still names it.
    window: WindowRef,
}

#[cfg(windows)]
impl Win32DragSource {
    fn new(transfer: Rc<OleTransfer>, window: WindowRef) -> Rc<Self> {
        Rc::new(Self { transfer, window })
    }
}

#[cfg(windows)]
impl PlatformDragSource for Win32DragSource {
    fn start_timing(&self) -> OsDragStart {
        crate::input::availability::DESKTOP_DRAG_START
    }

    fn start(&self, request: OsDragRequest) -> Result<(), DragError> {
        let kind = match request.press() {
            // A press the window no longer holds refuses: the buttons held
            // now belong to a later press, if to any.
            Some(press) => Some(
                crate::owner::windows::window_inputs()
                    .and_then(|inputs| inputs.press_kind(self.window, press))
                    .ok_or(Unsupported::new(UnsupportedReason::Unavailable))?,
            ),
            None => None,
        };
        self.transfer.start(self.window, request, kind)
    }
}

/// The hook on FLUI's window class that makes each window it creates an OLE
/// drop target, from then on taking drags from this process or another
/// (ADR-0211), through the transport of the loop that opened the window. It
/// keeps each window's registration from the window's creation to its
/// destruction (or `WM_NCDESTROY` for a window whose destruction was not
/// announced), which revokes it; the target reads the window's scale from the
/// window. The host lists it last, so a window activates TSF and gets its
/// touchpad viewport before it takes drags.
#[cfg(windows)]
#[derive(Default)]
pub(crate) struct DropTargetRegistration {
    windows: WindowTable<Rc<dyn DropTarget>>,
    /// The targets of the popups on the screen, each beside its window's.
    popups: RefCell<Vec<PopupTarget>>,
}

/// A popup of a window, and its target.
#[cfg(windows)]
struct PopupTarget {
    window: WindowRef,
    popup: HWND,
    target: Box<dyn DropTarget>,
}

#[cfg(windows)]
impl DropTargetRegistration {
    /// The hook of a class on an owner thread, with no window yet.
    pub(crate) fn new() -> Rc<Self> {
        let hook = Rc::new(Self::default());
        #[cfg(test)]
        testing::made(&hook);
        hook
    }

    /// Revoke a registration the table handed out, with no borrow held,
    /// since leaving runs the window's callbacks.
    fn revoke(taken: Option<(WindowRef, Rc<dyn DropTarget>)>) {
        if let Some((_, target)) = taken {
            target.revoke();
        }
    }

    /// Revoke the targets of the popups `gone` names, each with no borrow held, since leaving runs
    /// the window's callbacks.
    fn revoke_popups(&self, gone: impl Fn(&PopupTarget) -> bool) {
        loop {
            let taken = {
                let mut popups = self.popups.borrow_mut();
                let at = popups.iter().position(&gone);
                at.map(|at| popups.swap_remove(at))
            };
            let Some(taken) = taken else { return };
            taken.target.revoke();
        }
    }
}

#[cfg(windows)]
impl WindowMessages for DropTargetRegistration {
    fn created(&self, window: &CreatedWindow) {
        if let Some(target) = Rc::clone(&window.drag).register_target(window) {
            self.windows.put(window.window(), Rc::from(target));
        }
    }

    fn step(&self, window: WindowRef, step: WindowStep) {
        match step {
            WindowStep::PopupOpened(popup) => {
                // Registered with the table released: the diagnostics are code of others.
                let own = self.windows.read(window, Rc::clone);
                let target = own.and_then(|own| own.for_popup(popup));
                if let Some(target) = target {
                    self.popups.borrow_mut().push(PopupTarget {
                        window,
                        popup,
                        target,
                    });
                }
            }
            WindowStep::PopupHidden(popup) => self.revoke_popups(|held| held.popup == popup),
            _ => {}
        }
    }

    fn destroyed(&self, window: WindowRef) {
        self.revoke_popups(|held| held.window == window);
        Self::revoke(self.windows.take(window.identity()));
    }

    unsafe fn message(
        &self,
        hwnd: HWND,
        msg: u32,
        _wparam: WPARAM,
        _lparam: LPARAM,
    ) -> Option<LRESULT> {
        if msg == WM_NCDESTROY {
            // The window's last message: the targets of a window or popup whose
            // destruction was not announced go with it. Heard, not
            // answered.
            self.revoke_popups(|held| held.window.hwnd() == hwnd || held.popup == hwnd);
            Self::revoke(self.windows.take_handle(hwnd));
        }
        None
    }
}

/// The hooks made on this thread, for the tests that reach a window's drop
/// target as its class keeps it.
#[cfg(all(windows, test))]
pub(crate) mod testing {
    use std::cell::RefCell;
    use std::rc::{Rc, Weak};

    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Ole::IDropTarget;

    use super::DropTargetRegistration;
    use crate::owner::windows::WindowRef;

    thread_local! {
        /// The drop-target hook of every class made on this thread.
        static MADE: RefCell<Vec<Weak<DropTargetRegistration>>> = const { RefCell::new(Vec::new()) };
        /// Whether the last drop target revoked on this thread was revoked
        /// inside the thread's COM apartment; `None` until one is.
        pub(crate) static REVOKED_IN_APARTMENT: std::cell::Cell<Option<bool>> =
            const { std::cell::Cell::new(None) };
    }

    /// Record a class's hook, made on this thread.
    pub(super) fn made(hook: &Rc<DropTargetRegistration>) {
        MADE.with(|made| made.borrow_mut().push(Rc::downgrade(hook)));
    }

    /// What `read` makes of `window`'s registration, from any class made on
    /// this thread.
    fn read<R>(window: WindowRef, read: impl Fn(&dyn super::DropTarget) -> R) -> Option<R> {
        MADE.with(|made| {
            made.borrow()
                .iter()
                .filter_map(Weak::upgrade)
                .find_map(|hook| hook.windows.read(window, |target| read(&**target)))
        })
    }

    /// The drop target `window` registered, as OLE holds it.
    pub(crate) fn target_of(window: WindowRef) -> Option<IDropTarget> {
        read(window, |target| target.interface())
    }

    /// The drop targets of `window`'s popups on the screen, and the windows they are for.
    pub(crate) fn targets_of_popups(window: WindowRef) -> Vec<(HWND, IDropTarget)> {
        let of_window = |hook: std::rc::Rc<DropTargetRegistration>| {
            let popups = hook.popups.borrow();
            let own = popups.iter().filter(|held| held.window == window);
            own.map(|held| (held.popup, held.target.interface()))
                .collect::<Vec<_>>()
        };
        MADE.with(|made| {
            let made = made.borrow();
            made.iter()
                .filter_map(Weak::upgrade)
                .flat_map(of_window)
                .collect()
        })
    }

    /// The scale `window`'s drop target reports positions at.
    pub(crate) fn scale_of(
        window: WindowRef,
    ) -> Option<flui_foundation::geometry::DevicePixelRatio> {
        read(window, |target| target.scale())
    }
}

/// The `MK_*` bits of the mouse buttons held now, in this thread's input
/// state: the buttons whose release drops the session about to start.
#[cfg(windows)]
fn mouse_buttons_held() -> u32 {
    crate::input::windows::keys::MOUSE_BUTTONS
        .iter()
        .filter(|codes| {
            // SAFETY: a query of this thread's key state by a constant code.
            let state = unsafe { GetKeyState(i32::from(codes.virtual_key)) };
            state < 0
        })
        .fold(0, |held, codes| held | codes.key_state_bit)
}

/// The clipboard format `native` travels as; `None` when registration failed.
#[cfg(windows)]
fn clipboard_format(native: &NativeFormat) -> Option<u16> {
    let registered = |name: &str| {
        let name = HSTRING::from(name);
        // SAFETY: `name` is a live NUL-terminated string for the call.
        u16::try_from(unsafe { RegisterClipboardFormatW(&name) })
            .ok()
            .filter(|format| *format != 0)
    };
    match native {
        NativeFormat::UnicodeText => Some(CF_UNICODETEXT.0),
        NativeFormat::FileDrop => Some(CF_HDROP.0),
        NativeFormat::Html => registered(cf_html::NAME),
        NativeFormat::Named(name) => registered(name),
    }
}

/// The FLUI format a clipboard format of a foreign data object is, if any.
#[cfg(windows)]
fn native_of(format: u16) -> Option<NativeFormat> {
    match format {
        format if format == CF_UNICODETEXT.0 => Some(NativeFormat::UnicodeText),
        format if format == CF_HDROP.0 => Some(NativeFormat::FileDrop),
        // Registered formats live in 0xC000..=0xFFFF; predefined ones FLUI
        // does not announce.
        format if format >= 0xC000 => {
            // Room for the longest name a registered format has, which is
            // the longest type every host's drag reads, and its NUL.
            let mut name = [0_u16; crate::drag::offers::MAX_TYPE_LEN + 1];
            // SAFETY: the call writes at most `name.len()` units into the
            // live buffer and returns how many.
            let written = unsafe { GetClipboardFormatNameW(u32::from(format), &mut name) };
            let written = usize::try_from(written).ok().filter(|count| *count > 0)?;
            let name = String::from_utf16(&name[..written]).ok()?;
            Some(if name == cf_html::NAME {
                NativeFormat::Html
            } else {
                NativeFormat::Named(name)
            })
        }
        _ => None,
    }
}

/// The storage media FLUI can read from a foreign `IDataObject`.
#[cfg(windows)]
const READABLE_TYMEDS: u32 = (TYMED_HGLOBAL.0 | TYMED_ISTREAM.0) as u32;

/// The `FORMATETC` asking for `format` in global memory.
#[cfg(windows)]
const fn global_format(format: u16) -> FORMATETC {
    FORMATETC {
        cfFormat: format,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    }
}

/// The `FORMATETC` asking for `format` in global memory or a COM `IStream`.
#[cfg(windows)]
const fn readable_format(format: u16) -> FORMATETC {
    FORMATETC {
        cfFormat: format,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: READABLE_TYMEDS,
    }
}

/// The most a session identity's media type may take: far more than one
/// FLUI writes, and a bound on what a foreign object can make this read.
#[cfg(windows)]
const IDENTITY_MAX_BYTES: u64 = 4096;

/// What a foreign data object offers: its formats in its order, and the
/// session identity when it carries FLUI's. Of its format enumerator, the
/// first [`MAX_OFFERED_TYPES`](crate::drag::offers::MAX_OFFERED_TYPES)
/// entries are read, as every host's drag reads its source's types.
#[cfg(windows)]
fn describe(object: &IDataObject) -> Vec<(NativeFormat, RepresentationDescriptor)> {
    let mut formats = Vec::new();
    if let Ok(list) =
        // SAFETY: `object` is a live data object; the enumerator it returns is
        // owned here.
        unsafe { object.EnumFormatEtc(windows::Win32::System::Com::DATADIR_GET.0 as u32) }
    {
        // The other process's enumerator decides when it ends; a bound keeps
        // one that never does from holding `DragEnter`, and its source, here.
        for _ in 0..crate::drag::offers::MAX_OFFERED_TYPES {
            let mut entry = [FORMATETC::default()];
            let mut fetched = 0;
            // SAFETY: `entry` has room for the one entry asked for and
            // `fetched` is a live local; both outlive the call.
            let next = unsafe { list.Next(&mut entry, Some(&raw mut fetched)) };
            if next.is_err() || fetched == 0 {
                break;
            }
            let [entry] = entry;
            if !entry.ptd.is_null() {
                // SAFETY: an enumerated target device is the caller's to free.
                unsafe { windows::Win32::System::Com::CoTaskMemFree(Some(entry.ptd.cast())) };
            }
            if entry.tymed & READABLE_TYMEDS == 0 {
                continue;
            }
            if let Some(native) = native_of(entry.cfFormat)
                && !formats.contains(&native)
            {
                formats.push(native);
            }
        }
    }
    let identity_format =
        NativeFormat::Named(flui_platform::transfer::drag::IDENTITY_ESSENCE.to_owned());
    let identity = formats
        .contains(&identity_format)
        .then(|| {
            fetch(
                object,
                &identity_format,
                TransferLimits::default().with_max_bytes(IDENTITY_MAX_BYTES),
            )
            .ok()
        })
        .flatten()
        .and_then(|bytes| crossing::identity_descriptor(&bytes));
    offer_representations(formats, identity)
}

/// Fetch `native` from `object` as bytes, held to `limits`.
#[cfg(windows)]
fn fetch(
    object: &IDataObject,
    native: &NativeFormat,
    limits: TransferLimits,
) -> Result<Vec<u8>, TransferError> {
    Medium::of(object, native)
        .map_err(|_| TransferError::SourceGone)?
        .bytes(limits)
}

/// The payload `bytes`, fetched as `native`, hold of the representation
/// `descriptor` announces, held to `limits` as decoded too.
#[cfg(windows)]
fn decoded(
    native: &NativeFormat,
    descriptor: &RepresentationDescriptor,
    limits: TransferLimits,
    bytes: &[u8],
) -> Result<TransferPayload, TransferError> {
    let payload = decode(native, &descriptor.format, bytes)?;
    limits.enforce(payload.byte_len())?;
    Ok(payload)
}

/// What a data object answered a fetch with, released as it is dropped.
#[cfg(windows)]
struct Medium(STGMEDIUM);

#[cfg(windows)]
impl Medium {
    /// Fetch `native` from `object`, on the thread that serves it.
    ///
    /// # Errors
    ///
    /// The object's refusal, or COM's when its thread cannot be called.
    fn of(object: &IDataObject, native: &NativeFormat) -> windows_core::Result<Self> {
        let format = clipboard_format(native).ok_or(DV_E_FORMATETC)?;
        let request = readable_format(format);
        // SAFETY: `request` is a live, fully initialized `FORMATETC`; the
        // medium returned is the caller's, which `Drop` releases once.
        unsafe { object.GetData(&raw const request) }.map(Self)
    }

    /// A copy of the bytes it holds in global memory or an `IStream`, refused past `limits`.
    fn bytes(&self, limits: TransferLimits) -> Result<Vec<u8>, TransferError> {
        match self.0.tymed {
            tymed if tymed == TYMED_HGLOBAL.0 as u32 => {
                // SAFETY: a `TYMED_HGLOBAL` medium's union holds its global handle.
                read_global(unsafe { self.0.u.hGlobal }, limits)
            }
            tymed if tymed == TYMED_ISTREAM.0 as u32 => {
                // SAFETY: a `TYMED_ISTREAM` medium's union holds `ManuallyDrop<Option<IStream>>`.
                let stream = unsafe { &*self.0.u.pstm };
                let Some(stream) = stream.as_ref() else {
                    return Err(TransferError::SourceGone);
                };
                read_stream(stream, limits)
            }
            _ => Err(TransferError::SourceGone),
        }
    }
}

#[cfg(windows)]
impl Drop for Medium {
    fn drop(&mut self) {
        // SAFETY: the medium is the one `GetData` filled; released once.
        unsafe { ReleaseStgMedium(&raw mut self.0) };
    }
}

/// Copy a global allocation's bytes, refusing one past `limits`.
#[cfg(windows)]
fn read_global(global: HGLOBAL, limits: TransferLimits) -> Result<Vec<u8>, TransferError> {
    // SAFETY: `global` is the live handle of a medium the caller holds;
    // `GlobalSize` bounds the copy, which reads only while the lock holds.
    unsafe {
        let size = GlobalSize(global);
        limits.enforce(u64::try_from(size).unwrap_or(u64::MAX))?;
        let pointer = GlobalLock(global);
        if pointer.is_null() {
            return Err(TransferError::SourceGone);
        }
        let bytes = std::slice::from_raw_parts(pointer.cast::<u8>(), size).to_vec();
        let _ = GlobalUnlock(global);
        Ok(bytes)
    }
}

/// Read an `IStream`'s bytes in bounded chunks, refusing streams whose declared
/// or actual size exceeds `limits`.
#[cfg(windows)]
fn read_stream(stream: &IStream, limits: TransferLimits) -> Result<Vec<u8>, TransferError> {
    const CHUNK_SIZE: usize = 16 * 1024;
    let mut stat = STATSTG::default();
    // SAFETY: `stream` is live and `stat` is a writable stack local.
    if unsafe { stream.Stat(&raw mut stat, STATFLAG_NONAME) }.is_ok() {
        limits.enforce(stat.cbSize)?;
    }
    // Rewind seekable streams to start; non-seekable streams return `E_NOTIMPL` and read from
    // their current position.
    // SAFETY: `stream` is live and `plibNewPosition` is `None`.
    let _ = unsafe { stream.Seek(0, STREAM_SEEK_SET, None) };

    let mut bytes = Vec::new();
    let mut chunk = [0_u8; CHUNK_SIZE];
    loop {
        let mut read = 0_u32;
        // SAFETY: `chunk` is writable for `CHUNK_SIZE` bytes and `read` is a live local.
        let hr = unsafe {
            stream.Read(
                chunk.as_mut_ptr().cast(),
                u32::try_from(CHUNK_SIZE).expect("BUG: CHUNK_SIZE fits in u32"),
                Some(&raw mut read),
            )
        };
        if hr.is_err() {
            return Err(TransferError::SourceGone);
        }
        let count = usize::try_from(read).unwrap_or(CHUNK_SIZE).min(CHUNK_SIZE);
        if count == 0 {
            break;
        }
        let next_len = bytes.len().saturating_add(count);
        limits.enforce(u64::try_from(next_len).unwrap_or(u64::MAX))?;
        bytes.extend_from_slice(&chunk[..count]);
        if hr == S_FALSE {
            break;
        }
    }
    Ok(bytes)
}

#[cfg(all(test, windows))]
mod istream_tests {
    use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;

    use super::{read_stream, write_global};
    use flui_platform::transfer::{TransferError, TransferLimits};

    #[test]
    fn read_stream_reads_hglobal_backed_istream_and_enforces_limits() {
        let payload = b"hello from TYMED_ISTREAM";
        let global = write_global(payload).expect("allocate HGLOBAL");
        // SAFETY: `global` is a movable `HGLOBAL` transferred to the stream (`fDeleteOnRelease = true`).
        let stream = unsafe { CreateStreamOnHGlobal(global, true) }.expect("create IStream");

        // Advance past the start to confirm `read_stream` rewinds seekable streams.
        let mut scratch = [0_u8; 5];
        let mut skipped = 0_u32;
        // SAFETY: `scratch` and `skipped` are valid stack locals.
        let _ = unsafe { stream.Read(scratch.as_mut_ptr().cast(), 5, Some(&raw mut skipped)) };

        let got = read_stream(&stream, TransferLimits::default()).expect("read full stream");
        assert_eq!(got, payload);

        let refused = read_stream(&stream, TransferLimits::default().with_max_bytes(8));
        assert!(
            matches!(refused, Err(TransferError::TooLarge { .. })),
            "oversized IStream must be refused by TransferLimits, got {refused:?}"
        );
    }

    #[test]
    fn read_stream_handles_empty_stream() {
        use windows::Win32::Foundation::HGLOBAL;

        // SAFETY: `HGLOBAL::default()` asks `CreateStreamOnHGlobal` to allocate an empty stream.
        let stream =
            unsafe { CreateStreamOnHGlobal(HGLOBAL::default(), true) }.expect("empty stream");
        let got = read_stream(&stream, TransferLimits::default()).expect("read empty stream");
        assert_eq!(got, [] as [u8; 0]);
    }
}

/// A movable global allocation holding `bytes`, owned by the caller.
#[cfg(windows)]
fn write_global(bytes: &[u8]) -> windows_core::Result<HGLOBAL> {
    // SAFETY: the allocation is at least `bytes.len()` long, written only
    // while locked, and freed here if it cannot be locked.
    unsafe {
        let global = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes.len().max(1))?;
        let pointer = GlobalLock(global);
        if pointer.is_null() {
            let error = windows_core::Error::from_thread();
            let _ = GlobalFree(Some(global));
            return Err(error);
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), pointer.cast::<u8>(), bytes.len());
        let _ = GlobalUnlock(global);
        Ok(global)
    }
}
