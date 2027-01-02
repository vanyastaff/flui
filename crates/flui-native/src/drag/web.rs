//! HTML drag and drop, as target and as source (ADR-0312, ADR-0211 §11).
//!
//! [`WebTransfer`] is the platform's one [`DragTransport`]. A drag over
//! a window's canvas, from the page, another page or the OS, mints an offer
//! from the drag's `DataTransfer.types` and files. The browser keeps the data
//! out of reach until the drop, so a hover reads only the types (FLUI's
//! session identity rides in its type's parameters), and the drop copies
//! every announced representation out of the `DataTransfer` before the drop
//! event returns; requests are then served from memory, files read
//! asynchronously. Every answer the browser waits on is given in its event:
//! `dragenter` and `dragover` are cancelled only when the input callback
//! prevents their default and, for `dragover`, the target's cached feedback
//! accepts, with `dropEffect` naming the one accepted action. The drop event
//! returns with what became of the drop by then, which is all its source ever
//! hears; Chromium does not pass even that on, and tells the source the answer
//! of the last `dragover`. A drag that a canvas of the page started hears of a
//! drop on another from the drop itself. Files are read after the drop event, so
//! a drag that carries any is never a move.
//!
//! A window's [`WebDragSource`] starts an HTML drag. The browser starts one
//! only from its own drag gesture on a draggable element, decided at its
//! `dragstart`, and allows no data later, so the canvas is draggable while a
//! source is installed and `dragstart` asks, synchronously, whether a session
//! is waiting: one the runtime started on this press before the browser's
//! drag threshold, which then stores its representations eagerly. Otherwise
//! `dragstart` is cancelled, the press goes on as ordinary pointer input, and
//! a session the runtime starts later in that press is refused as
//! `DragError::Unsupported` (`Unavailable`: not in this press), so it stays in
//! its window.
//!
//! How `DataTransfer` types and effect names map to transfer formats and
//! actions is decided in [`mapping`] with no DOM call, so every host compiles
//! and checks it; the DOM side around it is the browser's alone.

#![forbid(unsafe_code)]

/// The decidable half of the backend (ADR-0312, ADR-0211 §11): how
/// `DataTransfer` types and effect names map to transfer formats and actions,
/// and what string a payload is stored as. Plain functions, so every host
/// checks them; the DOM side around them moves the values in and out of the
/// page.
///
/// The browser carries every representation as a string keyed by its
/// (lowercased) type, plus files. FLUI's session identity travels under its
/// full media type, parameters included, so a hover reads it from `types`
/// while the data itself is still out of reach.
#[forbid(unsafe_code)]
mod mapping {
    use flui_platform::transfer::drag::{OsDragProvider, OsDragTerms};
    use flui_platform::transfer::{
        DropConclusion, DropFeedback, Mime, RepresentationDescriptor, TransferActions,
        TransferFormat, TransferPayload,
    };

    use crate::drag::offers::{
        MAX_OFFERED_TYPES, MAX_TYPE_LEN, format_of, offered_types, payload_of_bytes,
    };

    /// The actions an `effectAllowed` value permits a drag that carries files
    /// or none. `uninitialized` (a drag from outside the page) and unknown
    /// values permit every action, as the browser does for them.
    ///
    /// Files are never moved: a page reads one only after the drop event, and by
    /// then the source was told how the drop ended. One told of a move would
    /// delete a file that the target may yet fail to read.
    #[must_use]
    pub(super) fn allowed_of(effect_allowed: &str, carries_files: bool) -> TransferActions {
        let mut allowed = match effect_allowed {
            "none" => TransferActions::empty(),
            "copy" => TransferActions::COPY,
            "move" => TransferActions::MOVE,
            "link" => TransferActions::LINK,
            "copyMove" => TransferActions::COPY | TransferActions::MOVE,
            "copyLink" => TransferActions::COPY | TransferActions::LINK,
            "linkMove" => TransferActions::LINK | TransferActions::MOVE,
            _ => TransferActions::all(),
        };
        if carries_files {
            allowed.remove(TransferActions::MOVE);
        }
        allowed
    }

    /// The `effectAllowed` value that permits `actions`; `"none"` for none.
    #[must_use]
    pub(super) fn effect_allowed_of(actions: TransferActions) -> &'static str {
        let (copy, moves, link) = (
            actions.contains(TransferActions::COPY),
            actions.contains(TransferActions::MOVE),
            actions.contains(TransferActions::LINK),
        );
        match (copy, moves, link) {
            (true, true, true) => "all",
            (true, true, false) => "copyMove",
            (true, false, true) => "copyLink",
            (false, true, true) => "linkMove",
            (true, false, false) => "copy",
            (false, true, false) => "move",
            (false, false, true) => "link",
            (false, false, false) => "none",
        }
    }

    /// The `dropEffect` a target answers with: the one action its cached
    /// feedback accepts among those the drag permits (copy, then move, then
    /// link), or `"none"`, which refuses the drop.
    #[must_use]
    pub(super) fn drop_effect(feedback: DropFeedback, allowed: TransferActions) -> &'static str {
        match feedback.resolve(allowed) {
            Some(action) if action == TransferActions::COPY => "copy",
            Some(action) if action == TransferActions::MOVE => "move",
            Some(action) if action == TransferActions::LINK => "link",
            _ => "none",
        }
    }

    /// The `dropEffect` a drop event returns with, which the HTML standard makes
    /// what the source hears at its `dragend`: the `effect` the drop had, unless
    /// the target failed to get what it asked for. A source that hears of a move
    /// deletes its original, so a move the target has not concluded by then is
    /// told as no drop at all: the worst of that is a second copy. Chromium tells
    /// the source the effect of the last `dragover` instead.
    #[must_use]
    pub(super) fn told_effect(
        effect: &'static str,
        conclusion: Option<DropConclusion>,
    ) -> &'static str {
        match conclusion {
            Some(DropConclusion::Failed) => "none",
            None if effect == "move" => "none",
            Some(DropConclusion::Taken) | None => effect,
        }
    }

    /// The action a `dropEffect` names; empty for `"none"` and unknown values.
    #[must_use]
    pub(super) fn action_of(drop_effect: &str) -> TransferActions {
        match drop_effect {
            "copy" => TransferActions::COPY,
            "move" => TransferActions::MOVE,
            "link" => TransferActions::LINK,
            _ => TransferActions::empty(),
        }
    }

    /// Where one announced representation comes from at the drop.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(super) enum DomSource {
        /// `getData` of this type.
        Data(String),
        /// The drag's file at this index of `DataTransfer.files`.
        File(usize),
    }

    /// The representations a hovering drag offers, in the browser's order: one
    /// per string type FLUI announces (the identity with its parameters, its
    /// declared length zero), then one per file, by its media type
    /// (`application/octet-stream` when the browser has none). The string
    /// types and the files are each read as every host's drag reads its
    /// source's types ([`offered_types`]): of the first
    /// [`MAX_OFFERED_TYPES`], a type longer than [`MAX_TYPE_LEN`] bytes is
    /// left out, a file keeping its index.
    #[must_use]
    pub(super) fn offered<'a>(
        types: impl IntoIterator<Item = &'a str>,
        file_types: impl IntoIterator<Item = &'a str>,
    ) -> Vec<(DomSource, RepresentationDescriptor)> {
        let mut offered: Vec<(DomSource, RepresentationDescriptor)> = Vec::new();
        for dom_type in offered_types(types) {
            let Some(format) = format_of(dom_type) else {
                continue;
            };
            if offered.iter().any(|(_, known)| known.format == format) {
                continue;
            }
            let declared_len = format.is_drag_identity().then_some(0);
            offered.push((
                DomSource::Data(dom_type.to_owned()),
                RepresentationDescriptor {
                    format,
                    declared_len,
                },
            ));
        }
        for (index, file_type) in file_types.into_iter().enumerate().take(MAX_OFFERED_TYPES) {
            if file_type.len() > MAX_TYPE_LEN {
                continue;
            }
            let mime = if file_type.is_empty() {
                "application/octet-stream"
            } else {
                file_type
            };
            let format = if mime.starts_with("image/") {
                TransferFormat::Image {
                    mime: Mime::new(mime),
                }
            } else {
                TransferFormat::Custom {
                    mime: Mime::new(mime),
                }
            };
            offered.push((
                DomSource::File(index),
                RepresentationDescriptor {
                    format,
                    declared_len: None,
                },
            ));
        }
        offered
    }

    /// The payload a `getData` string carries for `format`.
    #[must_use]
    pub(super) fn payload_of(format: &TransferFormat, text: String) -> TransferPayload {
        match format {
            TransferFormat::Text => TransferPayload::Text(text),
            TransferFormat::Html => TransferPayload::Html(text),
            // The browser's `text/uri-list` string is already the list
            // (RFC 2483): delivered as the browser gave it.
            TransferFormat::UriList => TransferPayload::Custom {
                mime: Mime::new("text/uri-list"),
                bytes: std::sync::Arc::from(text.into_bytes()),
            },
            TransferFormat::Image { .. } | TransferFormat::Custom { .. } => {
                payload_of_bytes(format, text.into_bytes())
            }
        }
    }

    /// A drag's provider panicked while it served a representation.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) struct ProviderPanicked;

    /// What a source stores at `dragstart`: the `DataTransfer` type and string of
    /// each representation of `terms` that `provider` serves and the browser
    /// can carry, in order. A representation the provider refuses is left out.
    ///
    /// # Errors
    ///
    /// [`ProviderPanicked`] when the provider panics: the panic is contained and
    /// reported here, and nothing after it is asked for. The caller still owns
    /// the session and ends it.
    pub(super) fn serve_stored(
        terms: &OsDragTerms,
        provider: &mut OsDragProvider,
    ) -> Result<Vec<(String, String)>, ProviderPanicked> {
        let mut out = Vec::new();
        for (index, descriptor) in terms.indexed() {
            let served = flui_foundation::panic::catch(|| provider(index));
            match served {
                Ok(Ok(payload)) => out.extend(stored(descriptor, &payload)),
                Ok(Err(error)) => {
                    tracing::debug!(%error, index = index.0, "a representation could not be served");
                }
                Err(failure) => {
                    // Discarded under containment (ADR-0281).
                    drop(failure);
                    crate::owner::panic_boundary::contain_owner_callback(|| {
                        tracing::error!("a drag's provider panicked");
                    });
                    return Err(ProviderPanicked);
                }
            }
        }
        Ok(out)
    }

    /// The `DataTransfer` type and string a source stores `payload` of
    /// `descriptor` as at `dragstart`, or `None` when the browser cannot carry
    /// it (bytes that are not UTF-8: `setData` takes strings).
    #[must_use]
    pub(super) fn stored(
        descriptor: &RepresentationDescriptor,
        payload: &TransferPayload,
    ) -> Option<(String, String)> {
        let dom_type = match &descriptor.format {
            TransferFormat::Text => "text/plain".to_owned(),
            TransferFormat::Html => "text/html".to_owned(),
            TransferFormat::UriList => "text/uri-list".to_owned(),
            TransferFormat::Image { mime } | TransferFormat::Custom { mime } => {
                mime.as_str().to_owned()
            }
        };
        let text = match payload {
            TransferPayload::Text(text) | TransferPayload::Html(text) => text.clone(),
            TransferPayload::Custom { bytes, .. } => std::str::from_utf8(bytes).ok()?.to_owned(),
        };
        Some((dom_type, text))
    }

    #[cfg(test)]
    mod tests;
}

// The DOM side, in the browser alone.

#[cfg(target_arch = "wasm32")]
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
};

#[cfg(target_arch = "wasm32")]
use rustc_hash::FxHashMap;

#[cfg(target_arch = "wasm32")]
use flui_foundation::{DataTransferId, geometry::Point};
#[cfg(target_arch = "wasm32")]
use flui_platform::{
    DragDropEvent, PlatformInput, Unsupported, UnsupportedReason,
    transfer::drag::{
        DragError, OsDragEnd, OsDragParts, OsDragRequest, OsDragStart, PlatformDragSource,
    },
    transfer::{
        DataTransferOffer, DragTransport, DropConclusion, DropFeedback, Mime,
        RepresentationDescriptor, RepresentationIndex, TransferActions, TransferError,
        TransferFormat, TransferLimits, TransferPayload, TransferRequest,
    },
};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::JsCast;

#[cfg(target_arch = "wasm32")]
use crate::{
    drag::offers::{OfferTable, payload_of_bytes},
    owner::panic_boundary::contain_owner_callback,
    owner::web::event::{answer, pointer_position},
    owner::web::{CanvasDrag, CanvasRegistration, HostDrag},
    owner::window_delivery::WindowDelivery,
};
#[cfg(target_arch = "wasm32")]
use mapping::{
    DomSource, action_of, allowed_of, drop_effect, effect_allowed_of, offered, payload_of,
    serve_stored, told_effect,
};

/// The `DataTransfer` type of `Files`, which names the files of a drag, not
/// a string representation.
#[cfg(target_arch = "wasm32")]
const FILES_TYPE: &str = "Files";

/// One announced representation, before and after the drop.
#[cfg(target_arch = "wasm32")]
enum AnnouncedItem {
    /// Hovering: where it will come from.
    Announced(DomSource),
    /// Copied out at the drop.
    Payload(TransferPayload),
    /// A file of the drop, read when requested.
    File(web_sys::File),
    /// Announced but absent from the drop.
    Missing,
}

/// The offers minted for drags over this platform's canvases.
#[derive(Default)]
#[cfg(target_arch = "wasm32")]
struct Offers {
    table: OfferTable,
    /// The answer each live offer's target last cached.
    feedback: FxHashMap<DataTransferId, DropFeedback>,
    /// What each live offer holds, by representation index.
    announced_items: FxHashMap<DataTransferId, Vec<AnnouncedItem>>,
}

/// The platform's HTML drag-and-drop transport (see the module doc).
#[derive(Default)]
#[cfg(target_arch = "wasm32")]
pub struct WebTransfer {
    offers: RefCell<Offers>,
    /// The drop whose event is being dispatched and what its target concluded so
    /// far: what the event returns with is what the source hears.
    dropping: Cell<Option<(DataTransferId, Option<DropConclusion>)>>,
    /// The action the last drop on one of the page's canvases came to, empty when its target did not
    /// take it: how a drag that started on one of them ended, whatever the browser says of it.
    landed: Cell<Option<TransferActions>>,
}

#[cfg(target_arch = "wasm32")]
impl std::fmt::Debug for WebTransfer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebTransfer").finish_non_exhaustive()
    }
}

#[cfg(target_arch = "wasm32")]
impl WebTransfer {
    fn open_offer(&self, offered: Vec<(DomSource, RepresentationDescriptor)>) -> DataTransferOffer {
        let (sources, representations): (Vec<_>, Vec<_>) = offered.into_iter().unzip();
        let representations: Arc<[RepresentationDescriptor]> = Arc::from(representations);
        let mut offers = self.offers.borrow_mut();
        let id = offers.table.mint(Arc::clone(&representations));
        offers.feedback.insert(id, DropFeedback::default());
        offers.announced_items.insert(
            id,
            sources.into_iter().map(AnnouncedItem::Announced).collect(),
        );
        DataTransferOffer::new(id, representations)
    }

    fn feedback(&self, id: DataTransferId) -> DropFeedback {
        self.offers
            .borrow()
            .feedback
            .get(&id)
            .copied()
            .unwrap_or_default()
    }

    /// Copy what `id` announced out of the drop's `transfer`, while the
    /// browser still allows it.
    fn materialize(&self, id: DataTransferId, transfer: &web_sys::DataTransfer) {
        let sources: Vec<(usize, DomSource)> = {
            let offers = self.offers.borrow();
            let Some(announced_items) = offers.announced_items.get(&id) else {
                return;
            };
            announced_items
                .iter()
                .enumerate()
                .filter_map(|(index, announced_item)| match announced_item {
                    AnnouncedItem::Announced(source) => Some((index, source.clone())),
                    _ => None,
                })
                .collect()
        };
        let representations = {
            let offers = self.offers.borrow();
            offers.table.get(id).map(Arc::clone)
        };
        let Some(representations) = representations else {
            return;
        };
        // DOM reads run outside the borrow: a getter can reach page script.
        let files = transfer.files();
        let read: Vec<(usize, AnnouncedItem)> = sources
            .into_iter()
            .map(|(index, source)| {
                let announced_item = match source {
                    DomSource::Data(dom_type) => match transfer.get_data(&dom_type) {
                        Ok(text) => {
                            AnnouncedItem::Payload(payload_of(&representations[index].format, text))
                        }
                        Err(_) => AnnouncedItem::Missing,
                    },
                    DomSource::File(at) => files
                        .as_ref()
                        .and_then(|files| files.get(u32::try_from(at).ok()?))
                        .map_or(AnnouncedItem::Missing, AnnouncedItem::File),
                };
                (index, announced_item)
            })
            .collect();
        let mut offers = self.offers.borrow_mut();
        if let Some(announced_items) = offers.announced_items.get_mut(&id) {
            for (index, value) in read {
                announced_items[index] = value;
            }
        }
    }

    fn is_live(&self, id: DataTransferId) -> bool {
        self.offers.borrow().table.get(id).is_some()
    }

    fn close_offer(&self, id: DataTransferId) {
        let removed = {
            let mut offers = self.offers.borrow_mut();
            let _ = offers.table.retire(id);
            offers.feedback.remove(&id);
            offers.announced_items.remove(&id)
        };
        drop(removed);
    }
}

/// What the window asks of the transport: its canvas's drop target and drag
/// source.
#[cfg(target_arch = "wasm32")]
impl HostDrag for WebTransfer {
    fn register(
        self: Rc<Self>,
        canvas: &web_sys::HtmlCanvasElement,
        delivery: &Rc<WindowDelivery>,
        registration: &mut dyn CanvasRegistration,
    ) -> Result<Box<dyn CanvasDrag>, crate::OpenWindowError> {
        Ok(Box::new(register(canvas, &self, delivery, registration)?))
    }
}

// HTML drag and drop.
#[cfg(target_arch = "wasm32")]
impl DragTransport for WebTransfer {
    fn request(
        &self,
        id: DataTransferId,
        representation: RepresentationIndex,
        limits: TransferLimits,
    ) -> TransferRequest {
        enum DroppedItem {
            Payload(TransferPayload),
            File(web_sys::File, TransferFormat),
        }
        let dropped_item = {
            let offers = self.offers.borrow();
            let Some(announced_items) = offers.announced_items.get(&id) else {
                return TransferRequest::ready(Err(TransferError::StaleOffer(id)));
            };
            match announced_items.get(usize::from(representation.0)) {
                None => {
                    return TransferRequest::ready(Err(TransferError::UnknownRepresentation {
                        id,
                        index: representation,
                    }));
                }
                Some(AnnouncedItem::Payload(payload)) => DroppedItem::Payload(payload.clone()),
                Some(AnnouncedItem::File(file)) => {
                    // The format the file was announced as, image or bytes.
                    let format = offers
                        .table
                        .get(id)
                        .and_then(|representations| {
                            representations
                                .get(usize::from(representation.0))
                                .map(|descriptor| descriptor.format.clone())
                        })
                        .unwrap_or_else(|| TransferFormat::Custom {
                            mime: Mime::new("application/octet-stream"),
                        });
                    DroppedItem::File(file.clone(), format)
                }
                // Before the drop the browser keeps the data from every
                // page; a missing one was announced but not delivered.
                Some(AnnouncedItem::Announced(_) | AnnouncedItem::Missing) => {
                    return TransferRequest::ready(Err(TransferError::SourceGone));
                }
            }
        };
        match dropped_item {
            DroppedItem::Payload(payload) => {
                TransferRequest::ready(limits.enforce(payload.byte_len()).map(|()| payload))
            }
            DroppedItem::File(file, format) => {
                // `File.size` is a non-negative double; the cast saturates.
                if let Err(error) = limits.enforce(file.size() as u64) {
                    return TransferRequest::ready(Err(error));
                }
                let (request, completer) = TransferRequest::pending();
                js_sys::futures::spawn_local(async move {
                    let result = js_sys::futures::JsFuture::from(file.array_buffer())
                        .await
                        .map(|buffer| js_sys::Uint8Array::new(&buffer).to_vec())
                        .map_err(|_| TransferError::SourceGone)
                        .and_then(|bytes| {
                            limits.enforce(u64::try_from(bytes.len()).unwrap_or(u64::MAX))?;
                            Ok(payload_of_bytes(&format, bytes))
                        });
                    completer.complete(result);
                });
                request
            }
        }
    }

    fn update_drop_feedback(&self, id: DataTransferId, feedback: DropFeedback) {
        if let Some(cached) = self.offers.borrow_mut().feedback.get_mut(&id) {
            *cached = feedback;
        }
    }

    fn conclude_drop(&self, id: DataTransferId, conclusion: DropConclusion) {
        if self.dropping.get() == Some((id, None)) {
            self.dropping.set(Some((id, Some(conclusion))));
        }
        self.close_offer(id);
    }
}

/// What a canvas's drag source is doing.
#[derive(Default)]
#[cfg(target_arch = "wasm32")]
enum Outgoing {
    /// Nothing started.
    #[default]
    Idle,
    /// The runtime started a session on this press; the browser's
    /// `dragstart` has not come yet.
    Waiting(OsDragRequest),
    /// The browser's drag runs.
    Running {
        allowed: TransferActions,
        on_end: flui_platform::transfer::drag::OsDragEndHook,
    },
}

/// A canvas's HTML drag source (see the module doc).
#[cfg(target_arch = "wasm32")]
struct WebDragSource {
    outgoing: RefCell<Outgoing>,
    /// A mouse or pen button is down on the canvas.
    pressed: Cell<bool>,
    /// The browser's `dragstart` of this press was cancelled: no HTML drag
    /// can start before the next press.
    refused: Cell<bool>,
    /// Whether the window still accepts sessions.
    open: Cell<bool>,
}

#[cfg(target_arch = "wasm32")]
impl WebDragSource {
    fn new() -> Self {
        Self {
            outgoing: RefCell::new(Outgoing::Idle),
            pressed: Cell::new(false),
            refused: Cell::new(false),
            open: Cell::new(true),
        }
    }

    /// End whatever session waits or runs, told it was cancelled.
    fn retire(&self) {
        self.open.set(false);
        self.end(OsDragEnd::Cancelled);
    }

    /// End the waiting or running session with `end`, outside the borrow.
    fn end(&self, end: OsDragEnd) {
        let outgoing = self.outgoing.replace(Outgoing::Idle);
        match outgoing {
            Outgoing::Idle => {}
            Outgoing::Waiting(request) => {
                let OsDragParts {
                    provider, on_end, ..
                } = request.into_parts();
                contain_owner_callback(|| drop(provider));
                contain_owner_callback(|| on_end(OsDragEnd::Cancelled));
            }
            Outgoing::Running { on_end, .. } => {
                contain_owner_callback(|| on_end(end));
            }
        }
    }

    /// The browser's `dragstart`: run the waiting session as an HTML drag,
    /// storing every representation in `transfer`, or refuse the drag.
    /// Returns whether it started.
    fn begin(&self, transfer: Option<&web_sys::DataTransfer>) -> bool {
        let waiting = std::mem::take(&mut *self.outgoing.borrow_mut());
        let Outgoing::Waiting(request) = waiting else {
            *self.outgoing.borrow_mut() = waiting;
            self.refused.set(true);
            return false;
        };
        let OsDragParts {
            terms,
            mut provider,
            on_end,
            ..
        } = request.into_parts();
        let allowed = terms.allowed();
        let Some(transfer) = transfer else {
            contain_owner_callback(|| drop(provider));
            contain_owner_callback(|| on_end(OsDragEnd::Cancelled));
            self.refused.set(true);
            return false;
        };
        let served = serve_stored(&terms, &mut provider);
        contain_owner_callback(|| drop(provider));
        // A provider that panicked ends its session here, before the drag
        // is refused: no later `dragend` would reach it.
        let Ok(served) = served else {
            contain_owner_callback(|| on_end(OsDragEnd::Cancelled));
            self.refused.set(true);
            return false;
        };
        for (dom_type, text) in served {
            if let Err(error) = transfer.set_data(&dom_type, &text) {
                tracing::debug!(?error, dom_type, "the browser refused a representation");
            }
        }
        transfer.set_effect_allowed(effect_allowed_of(allowed));
        *self.outgoing.borrow_mut() = Outgoing::Running { allowed, on_end };
        true
    }
}

#[cfg(target_arch = "wasm32")]
impl PlatformDragSource for WebDragSource {
    fn start_timing(&self) -> OsDragStart {
        crate::input::availability::WEB_DRAG_START
    }

    fn start(&self, request: OsDragRequest) -> Result<(), DragError> {
        let startable = self.open.get()
            && self.pressed.get()
            && !self.refused.get()
            && matches!(*self.outgoing.borrow(), Outgoing::Idle);
        if !startable {
            // The request is dropped here, outside any borrow: the session
            // stays in its window.
            let OsDragParts {
                provider, on_end, ..
            } = request.into_parts();
            contain_owner_callback(|| drop(provider));
            drop(on_end);
            return Err(Unsupported::new(UnsupportedReason::Unavailable).into());
        }
        *self.outgoing.borrow_mut() = Outgoing::Waiting(request);
        Ok(())
    }
}

/// The canvas's `draggable` as the page left it. Read through `Reflect`
/// rather than the typed getter, which throws on a canvas-like object whose
/// property is missing or not a boolean; such a canvas counts as not draggable.
#[cfg(target_arch = "wasm32")]
fn page_draggable(canvas: &web_sys::HtmlCanvasElement) -> bool {
    js_sys::Reflect::get(canvas, &wasm_bindgen::JsValue::from_str("draggable"))
        .ok()
        .and_then(|value| value.as_bool())
        .unwrap_or(false)
}

/// The source and target of one canvas, from registration to retirement.
#[cfg(target_arch = "wasm32")]
struct HtmlCanvasDrag {
    source: Rc<WebDragSource>,
    transfer: Rc<WebTransfer>,
    hover: Hover,
    canvas: web_sys::HtmlCanvasElement,
    was_draggable: bool,
}

#[cfg(target_arch = "wasm32")]
impl CanvasDrag for HtmlCanvasDrag {
    fn source(&self) -> Rc<dyn PlatformDragSource> {
        Rc::clone(&self.source) as Rc<dyn PlatformDragSource>
    }

    fn arm(&self) {
        self.canvas.set_draggable(true);
    }

    fn retire(&self) {
        if let Some((id, _)) = self.hover.take() {
            self.transfer.close_offer(id);
        }
        self.source.retire();
        self.canvas.set_draggable(self.was_draggable);
    }
}

/// The offer hovering a canvas and the actions its drag permits.
#[cfg(target_arch = "wasm32")]
type Hover = Rc<Cell<Option<(DataTransferId, TransferActions)>>>;

#[cfg(target_arch = "wasm32")]
fn transfer_of(event: &web_sys::Event) -> Option<web_sys::DataTransfer> {
    event
        .dyn_ref::<web_sys::DragEvent>()
        .and_then(web_sys::DragEvent::data_transfer)
}

#[cfg(target_arch = "wasm32")]
fn drag_position(event: &web_sys::Event) -> Point {
    pointer_position(event.unchecked_ref())
}

/// What a hovering drag offers ([`offered`]). Another page can name any
/// number of types, of any length.
#[cfg(target_arch = "wasm32")]
fn offered_by(transfer: &web_sys::DataTransfer) -> Vec<(DomSource, RepresentationDescriptor)> {
    use crate::drag::offers::MAX_OFFERED_TYPES;

    // Copied out no further than `offered` reads; the `Files` entry may take
    // one more place.
    let types: Vec<String> = transfer
        .types()
        .iter()
        .take(MAX_OFFERED_TYPES + 1)
        .filter_map(|value| value.as_string())
        .filter(|dom_type| dom_type != FILES_TYPE)
        .collect();
    let items = transfer.items();
    let file_types: Vec<String> = (0..items.length())
        .filter_map(|index| items.get(index))
        .filter(|item| item.kind() == "file")
        .take(MAX_OFFERED_TYPES)
        .map(|item| item.type_())
        .collect();
    offered(
        types.iter().map(String::as_str),
        file_types.iter().map(String::as_str),
    )
}

/// Register the canvas's drop target and drag source listeners.
#[cfg(target_arch = "wasm32")]
fn register(
    canvas: &web_sys::HtmlCanvasElement,
    transfer: &Rc<WebTransfer>,
    delivery: &Rc<WindowDelivery>,
    registration: &mut dyn CanvasRegistration,
) -> Result<HtmlCanvasDrag, crate::OpenWindowError> {
    let hover: Hover = Rc::default();
    let source = Rc::new(WebDragSource::new());

    // The target.
    for kind in ["dragenter", "dragover"] {
        let (transfer, delivery, hover) =
            (Rc::clone(transfer), Rc::clone(delivery), Rc::clone(&hover));
        registration.listen(
            canvas.as_ref(),
            kind,
            Rc::new(move |event: web_sys::Event| {
                let Some(data) = transfer_of(&event) else {
                    return;
                };
                let carries_files = data.types().includes(&FILES_TYPE.into(), 0);
                let allowed = allowed_of(&data.effect_allowed(), carries_files);
                let position = drag_position(&event);
                let (input, id) = if let Some((id, _)) = hover.get() {
                    if transfer.is_live(id) {
                        (
                            DragDropEvent::Moved {
                                id,
                                allowed,
                                position,
                            },
                            id,
                        )
                    } else {
                        if event.type_() == "dragover" {
                            data.set_drop_effect("none");
                            answer(&event, flui_platform::DispatchEventResult::default());
                            return;
                        }
                        let offer = transfer.open_offer(offered_by(&data));
                        let id = offer.id();
                        (
                            DragDropEvent::Entered {
                                offer,
                                allowed,
                                position: Some(position),
                            },
                            id,
                        )
                    }
                } else {
                    let offer = transfer.open_offer(offered_by(&data));
                    let id = offer.id();
                    (
                        DragDropEvent::Entered {
                            offer,
                            allowed,
                            position: Some(position),
                        },
                        id,
                    )
                };
                hover.set(Some((id, allowed)));
                let result = delivery.dispatch_input(PlatformInput::DragDrop(input));
                let effect = drop_effect(transfer.feedback(id), allowed);
                data.set_drop_effect(effect);
                // Cancelling `dragenter` makes the canvas the drag's target;
                // cancelling `dragover` accepts the drop with `dropEffect`.
                let accepts = event.type_() == "dragenter" || effect != "none";
                answer(
                    &event,
                    flui_platform::DispatchEventResult::resolved(
                        result.propagate,
                        result.default_prevented && accepts,
                    ),
                );
            }),
        )?;
    }
    {
        let (transfer, delivery, hover) =
            (Rc::clone(transfer), Rc::clone(delivery), Rc::clone(&hover));
        registration.listen(
            canvas.as_ref(),
            "dragleave",
            Rc::new(move |event: web_sys::Event| {
                let Some((id, _)) = hover.take() else {
                    return;
                };
                if !transfer.is_live(id) {
                    return;
                }
                let result =
                    delivery.dispatch_input(PlatformInput::DragDrop(DragDropEvent::Exited { id }));
                transfer.close_offer(id);
                answer(&event, result);
            }),
        )?;
    }
    {
        let (transfer, delivery, hover) =
            (Rc::clone(transfer), Rc::clone(delivery), Rc::clone(&hover));
        registration.listen(
            canvas.as_ref(),
            "drop",
            Rc::new(move |event: web_sys::Event| {
                let Some((id, allowed)) = hover.take() else {
                    return;
                };
                if !transfer.is_live(id) {
                    transfer.landed.set(Some(TransferActions::empty()));
                    if let Some(data) = transfer_of(&event) {
                        data.set_drop_effect("none");
                    }
                    return;
                }
                let effect = drop_effect(transfer.feedback(id), allowed);
                let action = action_of(effect);
                let data = transfer_of(&event);
                if action.is_empty() {
                    let result = delivery
                        .dispatch_input(PlatformInput::DragDrop(DragDropEvent::Exited { id }));
                    transfer.close_offer(id);
                    transfer.landed.set(Some(action));
                    if let Some(data) = &data {
                        data.set_drop_effect(effect);
                    }
                    answer(&event, result);
                    return;
                }
                if let Some(data) = &data {
                    transfer.materialize(id, data);
                }
                transfer.dropping.set(Some((id, None)));
                let result =
                    delivery.dispatch_input(PlatformInput::DragDrop(DragDropEvent::Dropped {
                        id,
                        action,
                        position: Some(drag_position(&event)),
                    }));
                let concluded = transfer
                    .dropping
                    .take()
                    .and_then(|(_, concluded)| concluded);
                let told = told_effect(effect, concluded);
                transfer.landed.set(Some(action_of(told)));
                if let Some(data) = &data {
                    data.set_drop_effect(told);
                }
                answer(&event, result);
            }),
        )?;
    }

    // The source.
    {
        let source = Rc::clone(&source);
        registration.listen(
            canvas.as_ref(),
            "pointerdown",
            Rc::new(move |event: web_sys::Event| {
                let pointer: &web_sys::PointerEvent = event.unchecked_ref();
                if pointer.pointer_type() != "touch" {
                    source.pressed.set(true);
                    source.refused.set(false);
                }
            }),
        )?;
    }
    for kind in ["pointerup", "pointercancel", "lostpointercapture"] {
        let source = Rc::clone(&source);
        registration.listen(
            canvas.as_ref(),
            kind,
            Rc::new(move |_: web_sys::Event| {
                source.pressed.set(false);
                // A session no `dragstart` took by the release never runs.
                if matches!(*source.outgoing.borrow(), Outgoing::Waiting(_)) {
                    source.end(OsDragEnd::Cancelled);
                }
            }),
        )?;
    }
    if let Some(window) = web_sys::window() {
        let blurred = Rc::clone(&source);
        registration.listen(
            window.as_ref(),
            "blur",
            Rc::new(move |_: web_sys::Event| {
                blurred.pressed.set(false);
                if matches!(*blurred.outgoing.borrow(), Outgoing::Waiting(_)) {
                    blurred.end(OsDragEnd::Cancelled);
                }
            }),
        )?;
        if let Some(document) = window.document() {
            let source = Rc::clone(&source);
            let doc = document.clone();
            registration.listen(
                document.as_ref(),
                "visibilitychange",
                Rc::new(move |_: web_sys::Event| {
                    if doc.hidden() {
                        source.pressed.set(false);
                        if matches!(*source.outgoing.borrow(), Outgoing::Waiting(_)) {
                            source.end(OsDragEnd::Cancelled);
                        }
                    }
                }),
            )?;
        }
    }
    {
        let (transfer, source) = (Rc::clone(transfer), Rc::clone(&source));
        registration.listen(
            canvas.as_ref(),
            "dragstart",
            Rc::new(move |event: web_sys::Event| {
                transfer.landed.set(None);
                if !source.begin(transfer_of(&event).as_ref()) {
                    event.prevent_default();
                }
            }),
        )?;
    }
    {
        let (transfer, source) = (Rc::clone(transfer), Rc::clone(&source));
        registration.listen(
            canvas.as_ref(),
            "dragend",
            Rc::new(move |event: web_sys::Event| {
                let effect = transfer_of(&event).map(|data| data.drop_effect());
                let landed = transfer.landed.take();
                let allowed = match &*source.outgoing.borrow() {
                    Outgoing::Running { allowed, .. } => *allowed,
                    _ => return,
                };
                let told = || {
                    effect
                        .as_deref()
                        .map_or(TransferActions::empty(), action_of)
                };
                let action = landed.unwrap_or_else(told) & allowed;
                source.end(if action.is_empty() {
                    OsDragEnd::Cancelled
                } else {
                    OsDragEnd::Dropped(action)
                });
            }),
        )?;
    }
    Ok(HtmlCanvasDrag {
        source,
        transfer: Rc::clone(transfer),
        hover,
        canvas: canvas.clone(),
        was_draggable: page_draggable(canvas),
    })
}
