//! Android drag and drop through `FluiView` (ADR-0211, ADR-0348).
//!
//! [`AndroidTransfer`] is the platform's one [`DragTransport`]. A drag
//! over the view mints an offer from its `ClipDescription` when it enters,
//! answers the view at once on the Java main thread, and queues the
//! `DragDropEvent`s for the owner. The drop is decided from the feedback the
//! target cached. The view holds the drop's `ClipData`, and its URI
//! permissions, under the offer's key before it asks, so nothing of the clip
//! crosses JNI at the drop: a request reads one representation, under its
//! limits, from the held clip. The clip's text, HTML and URI list are in this
//! process and are read on the requesting thread; a URI's bytes come from
//! another app's content provider and are read on a thread of their own
//! ([`reads`]), at most [`MAX_TRANSFERS`](crate::host::MAX_TRANSFERS) at once, more waiting their turn. A
//! read whose offer retires answers [`TransferError::SourceGone`] at once and
//! keeps its place until its thread ends; what it reads late is discarded.
//! Concluding the drop retires the offer and lets go of its clip and
//! permissions alone; a refused drop lets go of them at once, and so does
//! the view when it leaves the window. No completer is completed with the
//! drops locked.
//!
//! [`AndroidDragSource`] starts a system drag (`startDragAndDrop`, API 24)
//! when the runtime escalates one leaving the window. Android takes the whole
//! clip at the start, so every representation is served then; the view runs
//! the drag and reports its end, which reaches the request's end hook on the
//! owner thread.
//!
//! What a clip offers, how a read answers and what a FLUI drag carries is
//! decided in [`clip`], the offers, the drops and their conclusions in
//! [`drops`], and the order and the deadlines of the reads in [`reads`], with
//! no JNI call, so every host compiles and checks them; the JNI side around
//! them is Android's alone.

/// The decidable half of the backend (ADR-0348, ADR-0211): how a
/// `DragEvent`'s clip maps to an offer, how a read of the held clip answers a
/// request, what a FLUI drag puts in its `ClipData`, and how the source learns
/// the end. Plain values, so every host checks them; the JNI side around them
/// moves them across.
///
/// Android delivers a drag to a view through `View.onDragEvent` on the Java
/// main thread, which needs every answer at once: the view keeps receiving
/// the drag only if it accepts `ACTION_DRAG_STARTED`, and the drop's result is
/// the return of `ACTION_DROP`. FLUI's target answers on its owner thread, so
/// the drop is decided from the feedback the target cached for the offer, as
/// the Win32 and web targets decide theirs. Until the drop the clip's data is
/// out of reach and only its `ClipDescription` is known, so an offer is minted
/// from the description's media types; after it, the view holds the clip and
/// each request reads one representation of it.
#[forbid(unsafe_code)]
mod clip {
    use std::sync::Arc;

    use flui_platform::transfer::data::{
        DropConclusion, Mime, RepresentationDescriptor, TransferActions, TransferError,
        TransferFormat, TransferLimits, TransferPayload,
    };
    use flui_platform::transfer::drag::{IDENTITY_ESSENCE, OsDragEnd};

    use crate::drag::offers::{PathStyle, TransferUri};

    /// `View.DRAG_FLAG_GLOBAL`: the drag may leave the source's window.
    pub(super) const DRAG_FLAG_GLOBAL: i32 = 1 << 8;
    /// `View.DRAG_FLAG_GLOBAL_URI_READ`: a target may read the drag's URIs.
    pub(super) const DRAG_FLAG_GLOBAL_URI_READ: i32 = 1;

    /// `ClipDescription.MIMETYPE_TEXT_INTENT`, which FLUI cannot redeem.
    pub(super) const MIMETYPE_TEXT_INTENT: &str = "text/vnd.android.intent";

    /// Where one announced representation is read from once the drop is
    /// taken.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum ClipSource {
        /// The items' text, joined (`FluiView.readDropText`).
        Text,
        /// The first item's HTML (`FluiView.readDropText`).
        Html,
        /// Every item's URI (`FluiView.readDropUris`).
        UriList,
        /// The bytes behind the first URI (`FluiView.readDropBytes`), from
        /// another app's content provider.
        UriBytes,
        /// FLUI's session identity: its media type says everything.
        Identity,
    }

    /// The representations a drag of `mime_types` offers, in the description's
    /// order: text, HTML and a URI list as themselves, FLUI's identity with its
    /// parameters (declared length zero), and any other media type as the bytes
    /// of the clip's URI. Intents, duplicates and names that are not media types
    /// are not announced, and nothing past the types every host's drag reads
    /// ([`offered_types`](crate::drag::offers::offered_types)).
    #[must_use]
    pub(super) fn offered<'a>(
        mime_types: impl IntoIterator<Item = &'a str>,
    ) -> Vec<(ClipSource, RepresentationDescriptor)> {
        let mut offered: Vec<(ClipSource, RepresentationDescriptor)> = Vec::new();
        for mime in crate::drag::offers::offered_types(mime_types) {
            if mime == MIMETYPE_TEXT_INTENT {
                continue;
            }
            let Some(format) = crate::drag::offers::format_of(mime) else {
                continue;
            };
            if offered.iter().any(|(_, known)| known.format == format) {
                continue;
            }
            let identity = format.is_drag_identity();
            let source = match &format {
                TransferFormat::Text => ClipSource::Text,
                TransferFormat::Html => ClipSource::Html,
                TransferFormat::UriList => ClipSource::UriList,
                _ if identity => ClipSource::Identity,
                _ => ClipSource::UriBytes,
            };
            offered.push((
                source,
                RepresentationDescriptor {
                    format,
                    declared_len: identity.then_some(0),
                },
            ));
        }
        offered
    }

    /// The Java side of the `String[]` of media types `FluiView.mimeTypes`
    /// copies out of another application's `ClipDescription`: the calls
    /// [`read_type_names`] makes, which a native method's environment answers
    /// on Android and a stand-in in the tests.
    pub(super) trait TypeNames {
        /// A local reference to one element.
        type Element;
        /// A failed JNI call.
        type Error;

        /// How many elements the array has.
        fn len(&mut self) -> Result<usize, Self::Error>;

        /// A new local reference to element `index`; `None` for a `null`.
        fn element(&mut self, index: usize) -> Result<Option<Self::Element>, Self::Error>;

        /// The text of `element`, copied into this process.
        fn text(&mut self, element: &Self::Element) -> Result<String, Self::Error>;

        /// Let go of `element`'s local reference.
        fn release(&mut self, element: Self::Element);
    }

    /// The media types of `names`, read as the drag's offer is
    /// ([`offered_types`](crate::drag::offers::offered_types)): at most the
    /// first [`MAX_OFFERED_TYPES`](crate::drag::offers::MAX_OFFERED_TYPES)
    /// elements, a `null` skipped, one longer than
    /// [`MAX_TYPE_LEN`](crate::drag::offers::MAX_TYPE_LEN) bytes left out.
    /// One element's local reference lives at a time, so a native frame holds
    /// a bounded number however many the other application named (the local
    /// reference table of API 23 to 25 holds 512 for the whole thread).
    ///
    /// # Errors
    ///
    /// The first failed call; the array's other elements are not read.
    pub(super) fn read_type_names<A: TypeNames>(names: &mut A) -> Result<Vec<String>, A::Error> {
        let len = names.len()?.min(crate::drag::offers::MAX_OFFERED_TYPES);
        let mut read = Vec::with_capacity(len);
        for index in 0..len {
            let Some(element) = names.element(index)? else {
                continue;
            };
            let text = names.text(&element);
            names.release(element);
            let text = text?;
            if text.len() <= crate::drag::offers::MAX_TYPE_LEN {
                read.push(text);
            }
        }
        Ok(read)
    }

    /// What `FluiView` answered a read of the held clip with.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(super) enum ViewRead {
        /// `readDropText` or `readDropBytes`: the bytes, within the limit.
        Bytes(Vec<u8>),
        /// `readDropUris`: every item's URI, their list within the limit.
        Uris(Vec<String>),
        /// No answer: past the limit when `read` is, and otherwise nothing to
        /// read (the clip did not carry the representation, the drop was let
        /// go of, or the provider failed). `read` is the length the view
        /// counted, a lower bound of the size when it stopped past the limit.
        Stopped {
            /// What the view counted or read before it stopped.
            read: u64,
        },
    }

    /// The payload a request for `source` of `descriptor` resolves as, from
    /// what the view `read`, under `limits`: the session identity from its
    /// descriptor alone, text and HTML from their UTF-8, the URI list through
    /// [`TransferUri::list_payload`], and a URI's bytes as the format they
    /// were announced as. The delivered payload is held to `limits` again,
    /// whatever the view counted.
    ///
    /// # Errors
    ///
    /// [`TransferError::TooLarge`] past `limits`; [`TransferError::Decode`]
    /// for text that is not UTF-8; [`TransferError::SourceGone`] when the
    /// view had nothing to read, or answered with a read of another kind.
    pub(super) fn delivered(
        source: ClipSource,
        descriptor: &RepresentationDescriptor,
        read: ViewRead,
        limits: TransferLimits,
    ) -> Result<TransferPayload, TransferError> {
        let decode = || TransferError::Decode {
            format: descriptor.format.clone(),
        };
        let payload = match (source, read) {
            (ClipSource::Identity, _) => TransferPayload::Custom {
                mime: match &descriptor.format {
                    TransferFormat::Custom { mime } => mime.clone(),
                    _ => Mime::new(IDENTITY_ESSENCE),
                },
                bytes: Arc::from(Vec::new()),
            },
            (_, ViewRead::Stopped { read }) => {
                limits.enforce(read)?;
                return Err(TransferError::SourceGone);
            }
            (ClipSource::Text, ViewRead::Bytes(bytes)) => {
                TransferPayload::Text(String::from_utf8(bytes).map_err(|_| decode())?)
            }
            (ClipSource::Html, ViewRead::Bytes(bytes)) => {
                TransferPayload::Html(String::from_utf8(bytes).map_err(|_| decode())?)
            }
            (ClipSource::UriList, ViewRead::Uris(uris)) if !uris.is_empty() => {
                TransferUri::list_payload(uris.into_iter().map(TransferUri::Uri), PathStyle::Posix)
            }
            (ClipSource::UriBytes, ViewRead::Bytes(bytes)) => {
                crate::drag::offers::payload_of_bytes(&descriptor.format, bytes)
            }
            _ => return Err(TransferError::SourceGone),
        };
        limits.enforce(payload.byte_len())?;
        Ok(payload)
    }

    /// The actions a drag over FLUI permits. Android has no drop effects: a drag
    /// from another app is a copy. A drag this process started (its local state
    /// is set) permits what its source advertised.
    #[must_use]
    pub(super) fn incoming_allowed(own: Option<TransferActions>) -> TransferActions {
        own.unwrap_or(TransferActions::COPY)
    }

    /// What a FLUI drag puts in its `ClipData`.
    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub(super) struct ClipParts {
        /// The description's media types, the session identity among them.
        pub(super) mime_types: Vec<String>,
        /// The text item's text.
        pub(super) text: Option<String>,
        /// The text item's HTML.
        pub(super) html: Option<String>,
        /// One item per URI.
        pub(super) uris: Vec<String>,
    }

    impl ClipParts {
        /// The `startDragAndDrop` flags: always global, since a sibling window
        /// of the runtime is another window too, and letting targets read the
        /// URIs when there are any.
        #[must_use]
        pub(super) fn flags(&self) -> i32 {
            if self.uris.is_empty() {
                DRAG_FLAG_GLOBAL
            } else {
                DRAG_FLAG_GLOBAL | DRAG_FLAG_GLOBAL_URI_READ
            }
        }
    }

    /// The clip of a drag offering `representations`, each served (or not) as
    /// `payloads` says, in the same order.
    ///
    /// Text and HTML share the first item; each URI is an item of its own. A
    /// `file:` URI or a path is left out: Android refuses to let one leave the
    /// process through a clip (`FileUriExposedException` from API 24). Bytes have
    /// no place in a clip without a content provider, so a representation served
    /// as bytes is left out too, except FLUI's identity, which travels as its
    /// media type alone.
    #[must_use]
    pub(super) fn clip_parts(
        representations: &[RepresentationDescriptor],
        payloads: &[Option<TransferPayload>],
    ) -> ClipParts {
        let mut parts = ClipParts::default();
        for (descriptor, payload) in representations.iter().zip(payloads) {
            let identity = descriptor.format.is_drag_identity();
            let carried = match payload {
                _ if identity => true,
                Some(TransferPayload::Text(text)) => {
                    parts.text = Some(text.clone());
                    true
                }
                Some(TransferPayload::Html(html)) => {
                    parts.html = Some(html.clone());
                    true
                }
                Some(payload) => match TransferUri::list_of(payload, PathStyle::Posix) {
                    Some(uris) => {
                        let before = parts.uris.len();
                        parts
                            .uris
                            .extend(uris.into_iter().filter_map(|uri| match uri {
                                TransferUri::Uri(uri) if !uri.starts_with("file:") => Some(uri),
                                _ => None,
                            }));
                        parts.uris.len() > before
                    }
                    None => false,
                },
                None => false,
            };
            if carried {
                parts.mime_types.push(mime_type(&descriptor.format));
            }
        }
        parts
    }

    fn mime_type(format: &TransferFormat) -> String {
        match format {
            TransferFormat::Text => "text/plain".to_owned(),
            TransferFormat::Html => "text/html".to_owned(),
            TransferFormat::UriList => "text/uri-list".to_owned(),
            TransferFormat::Image { mime } | TransferFormat::Custom { mime } => {
                mime.as_str().to_owned()
            }
        }
    }

    /// How a FLUI drag ended, from `ACTION_DRAG_ENDED`'s result: refused or
    /// cancelled when no target took it; the action FLUI's own target took when
    /// it landed in this process, cancelled when that target did not get the
    /// data; otherwise copy when the drag allowed it, since another app's drop is
    /// a copy, else the one action it allowed first.
    #[must_use]
    pub(super) fn source_end(
        result: bool,
        own_drop: Option<(TransferActions, DropConclusion)>,
        allowed: TransferActions,
    ) -> OsDragEnd {
        if !result {
            return OsDragEnd::Cancelled;
        }
        if let Some((action, conclusion)) = own_drop {
            return match conclusion {
                DropConclusion::Taken => OsDragEnd::Dropped(action),
                DropConclusion::Failed => OsDragEnd::Cancelled,
            };
        }
        let action = [
            TransferActions::COPY,
            TransferActions::MOVE,
            TransferActions::LINK,
        ]
        .into_iter()
        .find(|action| allowed.contains(*action));
        action.map_or(OsDragEnd::Cancelled, OsDragEnd::Dropped)
    }

    #[cfg(test)]
    mod tests;
}

/// The drags over the view and the drops taken from them, as plain state:
/// each `DragEvent` the view reports becomes the [`DragDropEvent`]s it queues
/// and the answer it returns, a taken drop keeps where each representation is
/// read from until the target concludes it, and each read of a URI's bytes
/// waits for a place and is answered once. Every host checks it; the JNI side
/// around it reports the events, holds the clip in the view and runs the
/// reads.
///
/// A drop the target has not concluded keeps its offer, so drops overlap: a
/// new drag may enter, drop and conclude while an earlier drop is still being
/// read, and each conclusion retires its own offer alone.
#[cfg(any(target_os = "android", test))]
#[forbid(unsafe_code)]
mod drops {
    use rustc_hash::FxHashMap;
    use std::sync::Arc;
    use std::time::Instant;

    use flui_foundation::{DataTransferId, geometry::Point};
    use flui_platform::DragDropEvent;
    use flui_platform::transfer::data::{
        DataTransferOffer, DropConclusion, DropFeedback, RepresentationDescriptor,
        RepresentationIndex, TransferActions, TransferError, TransferLimits, TransferRequest,
    };

    use super::clip::{ClipSource, ViewRead, delivered, incoming_allowed, offered};
    use crate::drag::offers::OfferTable;
    use crate::drag::reads::{After, HoldsReads, Reads};

    /// `DragEvent.ACTION_DRAG_STARTED`.
    pub(super) const ACTION_DRAG_STARTED: i32 = 1;
    /// `DragEvent.ACTION_DRAG_LOCATION`.
    pub(super) const ACTION_DRAG_LOCATION: i32 = 2;
    /// `DragEvent.ACTION_DRAG_ENDED`.
    pub(super) const ACTION_DRAG_ENDED: i32 = 4;
    /// `DragEvent.ACTION_DRAG_ENTERED`.
    pub(super) const ACTION_DRAG_ENTERED: i32 = 5;
    /// `DragEvent.ACTION_DRAG_EXITED`.
    pub(super) const ACTION_DRAG_EXITED: i32 = 6;

    /// The key `FluiView` holds a taken drop's clip and URI permissions under:
    /// the offer's whole identity, generation included, so a concluded offer
    /// never lets go of a later one's. Never zero, which the view reads as no
    /// offer.
    #[must_use]
    pub(super) fn java_key(id: DataTransferId) -> i64 {
        id.as_u64().cast_signed()
    }

    /// How a request for one representation of a taken drop goes on.
    #[derive(Debug)]
    pub(super) enum Requested {
        /// Read from the held clip on the requesting thread, which is in this
        /// process: its text, HTML or URI list, under the view's `key`.
        Clip {
            /// The drop's [`java_key`].
            key: i64,
            /// What the read is.
            source: ClipSource,
            /// The representation as announced.
            descriptor: RepresentationDescriptor,
        },
        /// Answered already, or waiting for a read of a URI's bytes.
        Request(TransferRequest),
    }

    /// A read of a URI's bytes, on a thread of its own ([`crate::drag::reads`]).
    #[derive(Debug)]
    pub(in crate::drag) struct UriRead {
        /// The drop's [`java_key`].
        pub(super) key: i64,
        /// The representation as announced.
        pub(super) descriptor: RepresentationDescriptor,
        /// The request's limits.
        pub(super) limits: TransferLimits,
    }

    /// FLUI's own drag dropped on FLUI's own target.
    struct OwnDrop {
        id: DataTransferId,
        /// What the target took it as.
        action: TransferActions,
        conclusion: Option<DropConclusion>,
        /// `ACTION_DRAG_ENDED` came, which does not wait for the conclusion.
        ended: bool,
    }

    /// What a conclusion leaves the host to do.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(super) struct Concluded {
        /// The view lets go of the drop's clip and URI permissions.
        pub(super) releases: bool,
        /// The source of FLUI's own drag hears that it ended.
        pub(super) ends_own: bool,
    }

    #[derive(Default)]
    pub(in crate::drag) struct Drops {
        table: OfferTable,
        /// The answer each live offer's target last cached.
        feedback: FxHashMap<DataTransferId, DropFeedback>,
        /// Where each representation of a hovering offer is read from once
        /// it drops.
        sources: FxHashMap<DataTransferId, Vec<ClipSource>>,
        /// Where each representation of a taken drop is read from.
        dropped: FxHashMap<DataTransferId, Vec<ClipSource>>,
        /// The offer over the view and the actions its drag permits.
        hover: Option<(DataTransferId, TransferActions)>,
        /// The media types of the drag in progress, from `ACTION_DRAG_STARTED`.
        description: Vec<String>,
        /// What FLUI's own running drag advertised.
        own: Option<TransferActions>,
        /// The drop of FLUI's own drag on FLUI's own target.
        own_drop: Option<OwnDrop>,
        /// The reads of URIs' bytes.
        reads: Reads<UriRead>,
    }

    impl HoldsReads for Drops {
        type Job = UriRead;

        fn reads(&mut self) -> &mut Reads<UriRead> {
            &mut self.reads
        }
    }

    impl Drops {
        fn mint(&mut self, mime_types: &[String]) -> DataTransferOffer {
            let (sources, representations): (Vec<ClipSource>, Vec<RepresentationDescriptor>) =
                offered(mime_types.iter().map(String::as_str))
                    .into_iter()
                    .unzip();
            let representations: Arc<[RepresentationDescriptor]> = Arc::from(representations);
            let id = self.table.mint(Arc::clone(&representations));
            self.feedback.insert(id, DropFeedback::default());
            self.sources.insert(id, sources);
            DataTransferOffer::new(id, representations)
        }

        /// Retire `id`. Only a taken drop has reads, and only
        /// [`Self::conclude`] retires one, so the reads are its to answer.
        fn close(&mut self, id: DataTransferId) {
            let _ = self.table.retire(id);
            self.feedback.remove(&id);
            self.sources.remove(&id);
            self.dropped.remove(&id);
        }

        /// The hovering offer leaves the view, if one is over it.
        fn leave(&mut self, events: &mut Vec<DragDropEvent>) {
            if let Some((id, _)) = self.hover.take() {
                events.push(DragDropEvent::Exited { id });
                self.close(id);
            }
        }

        /// One `DragEvent` other than the drop: what the view answers, with
        /// the events it queues for the owner. `position` is in logical
        /// pixels; `local` is whether this activity started the drag.
        pub(super) fn drag(
            &mut self,
            action: i32,
            position: (f64, f64),
            mime_types: &[String],
            local: bool,
            events: &mut Vec<DragDropEvent>,
        ) -> bool {
            match action {
                ACTION_DRAG_STARTED => {
                    self.description = mime_types.to_vec();
                }
                ACTION_DRAG_ENTERED => {
                    self.leave(events);
                    let types = if mime_types.is_empty() {
                        self.description.clone()
                    } else {
                        mime_types.to_vec()
                    };
                    let allowed = incoming_allowed(self.own.filter(|_| local));
                    let offer = self.mint(&types);
                    self.hover = Some((offer.id(), allowed));
                    events.push(DragDropEvent::Entered {
                        offer,
                        allowed,
                        position: None,
                    });
                }
                ACTION_DRAG_LOCATION => {
                    if let Some((id, allowed)) = self.hover {
                        events.push(DragDropEvent::Moved {
                            id,
                            allowed,
                            position: Point::new(position.0, position.1),
                        });
                    }
                }
                ACTION_DRAG_EXITED => self.leave(events),
                ACTION_DRAG_ENDED => {
                    self.leave(events);
                    self.description.clear();
                }
                _ => return false,
            }
            true
        }

        /// The [`java_key`] of the hovering offer, under which the view holds
        /// the clip before it asks for the drop; 0 when none hovers.
        #[must_use]
        pub(super) fn hover_key(&self) -> i64 {
            self.hover.map_or(0, |(id, _)| java_key(id))
        }

        /// `ACTION_DROP` of the clip the view holds under `key`: the event the
        /// drop queues and whether it is taken, from the target's cached
        /// feedback. `None` when no offer hovers or `key` names another one,
        /// which changes nothing. No item of the clip is read here: a taken
        /// drop keeps where each representation is read from until
        /// [`Self::conclude`].
        pub(super) fn take_drop(
            &mut self,
            key: i64,
            position: (f64, f64),
            local: bool,
        ) -> Option<(DragDropEvent, bool)> {
            let (id, allowed) = self.hover.filter(|(id, _)| java_key(*id) == key)?;
            self.hover = None;
            let feedback = self.feedback.get(&id).copied().unwrap_or_default();
            let Some(action) = feedback.resolve(allowed) else {
                self.close(id);
                return Some((DragDropEvent::Exited { id }, false));
            };
            let sources = self.sources.remove(&id).unwrap_or_default();
            self.dropped.insert(id, sources);
            if local && self.own.is_some() {
                self.own_drop = Some(OwnDrop {
                    id,
                    action,
                    conclusion: None,
                    ended: false,
                });
            }
            Some((
                DragDropEvent::Dropped {
                    id,
                    action,
                    position: Some(Point::new(position.0, position.1)),
                },
                true,
            ))
        }

        /// A request for representation `index` of the dropped offer `id`
        /// under `limits`, at `now`: read from the clip at once, answered from the
        /// descriptor alone (the session identity), or queued as a read of a
        /// URI's bytes, which `after` starts when it finds a place.
        ///
        /// An error is answered at once: [`TransferError::SourceGone`] before
        /// the drop, while the clip's data is out of reach;
        /// [`TransferError::StaleOffer`] for a retired offer;
        /// [`TransferError::UnknownRepresentation`] past the offer's.
        pub(super) fn request(
            &mut self,
            id: DataTransferId,
            index: RepresentationIndex,
            limits: TransferLimits,
            now: Instant,
            after: &mut After<UriRead>,
        ) -> Requested {
            let (source, descriptor) = match self.source(id, index) {
                Ok(found) => found,
                Err(error) => return Requested::Request(TransferRequest::ready(Err(error))),
            };
            match source {
                ClipSource::Identity => Requested::Request(TransferRequest::ready(delivered(
                    source,
                    &descriptor,
                    ViewRead::Stopped { read: 0 },
                    limits,
                ))),
                ClipSource::UriBytes => {
                    let read = UriRead {
                        key: java_key(id),
                        descriptor,
                        limits,
                    };
                    Requested::Request(self.reads.ask(id, read, now, after))
                }
                ClipSource::Text | ClipSource::Html | ClipSource::UriList => Requested::Clip {
                    key: java_key(id),
                    source,
                    descriptor,
                },
            }
        }

        fn source(
            &self,
            id: DataTransferId,
            index: RepresentationIndex,
        ) -> Result<(ClipSource, RepresentationDescriptor), TransferError> {
            let Some(sources) = self.dropped.get(&id) else {
                return Err(if self.sources.contains_key(&id) {
                    TransferError::SourceGone
                } else {
                    TransferError::StaleOffer(id)
                });
            };
            let at = usize::from(index.0);
            let unknown = || TransferError::UnknownRepresentation { id, index };
            let source = *sources.get(at).ok_or_else(unknown)?;
            let descriptor = self
                .table
                .get(id)
                .and_then(|representations| representations.get(at))
                .cloned()
                .ok_or_else(unknown)?;
            Ok((source, descriptor))
        }

        /// The target's answer for the live offer `id`, cached for the drop.
        pub(super) fn update_feedback(&mut self, id: DataTransferId, feedback: DropFeedback) {
            if let Some(cached) = self.feedback.get_mut(&id) {
                *cached = feedback;
            }
        }

        /// The target is done with the drop of `id`: its offer retires, its
        /// reads answer `SourceGone` through `after` ([`Reads::retire`]), and
        /// the view lets go of the clip and the URI permissions of a taken drop.
        /// A stale, hovering or repeated conclusion has nothing to let go of.
        pub(super) fn conclude(
            &mut self,
            id: DataTransferId,
            conclusion: DropConclusion,
            after: &mut After<UriRead>,
        ) -> Concluded {
            let releases = self.dropped.contains_key(&id);
            self.close(id);
            self.reads.retire(id, after);
            let own = self
                .own_drop
                .as_mut()
                .filter(|drop| drop.id == id && drop.conclusion.is_none());
            let ends_own = own.is_some_and(|drop| {
                drop.conclusion = Some(conclusion);
                drop.ended
            });
            Concluded { releases, ends_own }
        }

        /// FLUI's own drag started with `allowed`, or ended (`None`).
        pub(super) fn set_own(&mut self, allowed: Option<TransferActions>) {
            self.own = allowed;
            self.own_drop = None;
        }

        /// `ACTION_DRAG_ENDED` of FLUI's own drag: whether its source hears it now.
        /// A drop on FLUI's own target ends the drag once that target concludes it,
        /// since a source that hears of a move deletes its original; the source
        /// then hears it from [`Self::conclude`].
        #[must_use]
        pub(super) fn own_ended(&mut self) -> bool {
            let Some(drop) = &mut self.own_drop else {
                return true;
            };
            drop.ended = true;
            drop.conclusion.is_some()
        }

        /// The action FLUI's target took when FLUI's own drag dropped on it, and
        /// what became of the drop.
        pub(super) fn take_own_drop(&mut self) -> Option<(TransferActions, DropConclusion)> {
            let drop = self.own_drop.take()?;
            Some((drop.action, drop.conclusion?))
        }
    }
    #[cfg(test)]
    mod tests;
}

// The JNI side, on Android alone.

#[cfg(target_os = "android")]
use std::{
    cell::RefCell,
    num::NonZeroU64,
    rc::Rc,
    sync::{Arc, Weak},
    time::Instant,
};

#[cfg(target_os = "android")]
use flui_foundation::sync::CrossThreadMutex;
#[cfg(target_os = "android")]
use flui_foundation::{DataTransferId, panic::catch};
#[cfg(target_os = "android")]
use flui_platform::{
    Unsupported, UnsupportedReason,
    transfer::data::{
        DragTransport, DropConclusion, DropFeedback, RepresentationIndex, TransferActions,
        TransferError, TransferLimits, TransferPayload, TransferRequest,
    },
    transfer::drag::{
        DragError, OsDragEndHook, OsDragParts, OsDragRequest, OsDragStart, PlatformDragSource,
    },
};
#[cfg(target_os = "android")]
use jni::{
    Env, JValue, jni_sig, jni_str,
    objects::{JByteArray, JLongArray, JObject, JObjectArray, JString},
};

#[cfg(target_os = "android")]
use crate::{
    drag::reads::{self, After, ReadSource},
    owner::android::java_view::{ActivityDragSource, JavaView, ViewEvent, ViewTransfer},
    owner::panic_boundary::contain_owner_callback,
    version::gate::Since,
    version::gate::android::{AndroidApi, DragSource},
};
#[cfg(target_os = "android")]
use clip::{ClipSource, TypeNames, ViewRead, clip_parts, delivered, read_type_names, source_end};
#[cfg(target_os = "android")]
use drops::{ACTION_DRAG_ENDED, Drops, Requested, UriRead, java_key};

/// The size of the drag shadow, in logical pixels.
#[cfg(target_os = "android")]
const SHADOW: f64 = 48.0;

/// The media types `nativeDrag` received ([`read_type_names`]): a `null`
/// array is empty.
///
/// # Errors
///
/// The first failed JNI call.
#[cfg(target_os = "android")]
fn drag_types(env: &mut Env<'_>, array: &JObjectArray<'_>) -> jni::errors::Result<Vec<String>> {
    if array.is_null() {
        return Ok(Vec::new());
    }
    read_type_names(&mut JavaTypeNames { env, array })
}

/// A native method's environment over the array `nativeDrag` received.
#[cfg(target_os = "android")]
struct JavaTypeNames<'a, 'env, 'array> {
    env: &'a mut Env<'env>,
    array: &'a JObjectArray<'array>,
}

#[cfg(target_os = "android")]
impl<'env> TypeNames for JavaTypeNames<'_, 'env, '_> {
    type Element = JString<'env>;
    type Error = jni::errors::Error;

    fn len(&mut self) -> jni::errors::Result<usize> {
        self.array.len(self.env)
    }

    fn element(&mut self, index: usize) -> jni::errors::Result<Option<JString<'env>>> {
        let element = self.array.get_element(self.env, index)?;
        let text = self.env.cast_local::<JString<'_>>(element)?;
        Ok((!text.is_null()).then_some(text))
    }

    fn text(&mut self, element: &JString<'env>) -> jni::errors::Result<String> {
        element.try_to_string(self.env)
    }

    fn release(&mut self, element: JString<'env>) {
        self.env.delete_local_ref(element);
    }
}

/// The platform's drag-and-drop transport (see the module doc).
#[cfg(target_os = "android")]
#[derive(Clone)]
pub struct AndroidTransfer {
    view: Weak<JavaView>,
    /// Shared with the threads that read URIs' bytes.
    drops: Arc<CrossThreadMutex<Drops>>,
}

#[cfg(target_os = "android")]
impl std::fmt::Debug for AndroidTransfer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AndroidTransfer").finish_non_exhaustive()
    }
}

#[cfg(target_os = "android")]
impl ViewTransfer for AndroidTransfer {
    fn mime_types(
        &self,
        env: &mut Env<'_>,
        array: &JObjectArray<'_>,
    ) -> jni::errors::Result<Vec<String>> {
        drag_types(env, array)
    }

    /// One `DragEvent` other than the drop, on the Java main thread: what the
    /// view answers. `position` is in logical pixels; `local` is whether this
    /// activity started the drag (for `ACTION_DRAG_ENDED`, whether the view
    /// did).
    fn drag(
        &self,
        view: &JavaView,
        action: i32,
        position: (f64, f64),
        mime_types: &[String],
        local: bool,
        result: bool,
    ) -> bool {
        let mut events = Vec::new();
        let answer = self
            .drops
            .lock()
            .drag(action, position, mime_types, local, &mut events);
        for event in events {
            view.push_drag(event);
        }
        if action == ACTION_DRAG_ENDED && local && self.drops.lock().own_ended() {
            view.push_event(ViewEvent::DragEnded { result });
        }
        answer
    }

    fn hover_key(&self) -> i64 {
        self.drops.lock().hover_key()
    }

    /// `ACTION_DROP` of the clip the view holds under `key`: whether the drop
    /// is taken. Nothing of the clip crosses here; a request reads it until
    /// the target concludes the drop.
    fn take_drop(&self, view: &JavaView, key: i64, position: (f64, f64), local: bool) -> bool {
        let taken = self.drops.lock().take_drop(key, position, local);
        let Some((event, taken)) = taken else {
            return false;
        };
        view.push_drag(event);
        taken
    }

    fn set_own(&self, allowed: Option<TransferActions>) {
        self.drops.lock().set_own(allowed);
    }

    fn take_own_drop(&self) -> Option<(TransferActions, DropConclusion)> {
        self.drops.lock().take_own_drop()
    }

    fn drag_source(&self, view: Arc<JavaView>, api: AndroidApi) -> Rc<dyn ActivityDragSource> {
        Rc::new(AndroidDragSource::new(view, api))
    }
}

#[cfg(target_os = "android")]
impl AndroidTransfer {
    /// The transport of `view`, which it reaches back weakly: the Android
    /// table's [`ViewTransfer`].
    pub(crate) fn for_view(view: Weak<JavaView>) -> Arc<dyn ViewTransfer> {
        Arc::new(Self {
            view,
            drops: Arc::default(),
        })
    }
}

#[cfg(target_os = "android")]
impl DragTransport for AndroidTransfer {
    fn request(
        &self,
        id: DataTransferId,
        representation: RepresentationIndex,
        limits: TransferLimits,
    ) -> TransferRequest {
        let mut after = After::default();
        let requested =
            self.drops
                .lock()
                .request(id, representation, limits, Instant::now(), &mut after);
        reads::run(self, after);
        match requested {
            Requested::Request(request) => request,
            Requested::Clip {
                key,
                source,
                descriptor,
            } => {
                let read = self
                    .view
                    .upgrade()
                    .map_or(ViewRead::Stopped { read: 0 }, |view| {
                        read_clip(&view, key, source, limits)
                    });
                TransferRequest::ready(delivered(source, &descriptor, read, limits))
            }
        }
    }

    fn update_drop_feedback(&self, id: DataTransferId, feedback: DropFeedback) {
        self.drops.lock().update_feedback(id, feedback);
    }

    fn conclude_drop(&self, id: DataTransferId, conclusion: DropConclusion) {
        // Another application's source was told as ACTION_DROP returned; FLUI's own
        // hears it here.
        let mut after = After::default();
        let concluded = self.drops.lock().conclude(id, conclusion, &mut after);
        if let Some(view) = self.view.upgrade() {
            if concluded.ends_own {
                view.push_event(ViewEvent::DragEnded { result: true });
            }
            if concluded.releases {
                let offer = java_key(id);
                view.post(move |env, view| {
                    env.call_method(
                        view,
                        jni_str!("releaseDrop"),
                        jni_sig!("(J)V"),
                        &[JValue::Long(offer)],
                    )
                    .map(drop)
                });
            }
        }
        reads::run(self, after);
    }
}

/// The bytes of a taken drop's URIs, read through the view, whose content
/// resolver opens them.
#[cfg(target_os = "android")]
impl ReadSource for AndroidTransfer {
    type Held = Drops;

    fn held(&self) -> &CrossThreadMutex<Drops> {
        &self.drops
    }

    fn read(&self, ticket: NonZeroU64, read: UriRead) -> Result<TransferPayload, TransferError> {
        let bytes = self
            .view
            .upgrade()
            .map_or(ViewRead::Stopped { read: 0 }, |view| {
                read_bytes(&view, read.key, ticket, read.limits)
            });
        delivered(ClipSource::UriBytes, &read.descriptor, bytes, read.limits)
    }

    /// `FluiView.cancelDropRead`: an open in progress is cancelled and an open
    /// stream closed, which makes a blocked read throw.
    fn cancel(&self, ticket: NonZeroU64) {
        let Some(view) = self.view.upgrade() else {
            return;
        };
        let Some(target) = view.view() else {
            return;
        };
        let cancelled = view.attached(|env| {
            env.call_method(
                target.as_ref(),
                jni_str!("cancelDropRead"),
                jni_sig!("(J)V"),
                &[JValue::Long(ticket.get().cast_signed())],
            )
            .map(drop)
        });
        if let Err(error) = cancelled {
            tracing::warn!(target: "flui_native::android", %error, "a dropped URI read was not cancelled");
        }
    }
}

/// Representation `source` of the drop the view holds under `key`, read on
/// the calling thread: the clip's text, HTML or URIs, in this process.
#[cfg(target_os = "android")]
fn read_clip(view: &JavaView, key: i64, source: ClipSource, limits: TransferLimits) -> ViewRead {
    match source {
        ClipSource::Text | ClipSource::Html => {
            let html = source == ClipSource::Html;
            view_read(view, limits, |env, target, limit, count| {
                let text = env
                    .call_method(
                        target,
                        jni_str!("readDropText"),
                        jni_sig!("(JZJ[J)[B"),
                        &[
                            JValue::Long(key),
                            JValue::Bool(html),
                            JValue::Long(limit),
                            JValue::Object(count),
                        ],
                    )?
                    .l()?;
                byte_array(env, text)
            })
        }
        ClipSource::UriList => view_read(view, limits, |env, target, limit, count| {
            let uris = env
                .call_method(
                    target,
                    jni_str!("readDropUris"),
                    jni_sig!("(JJ[J)[Ljava/lang/String;"),
                    &[
                        JValue::Long(key),
                        JValue::Long(limit),
                        JValue::Object(count),
                    ],
                )?
                .l()?;
            if uris.is_null() {
                return Ok(None);
            }
            let uris = env.cast_local::<JObjectArray<'_>>(uris)?;
            let len = uris.len(env)?;
            let mut out = Vec::with_capacity(len);
            for index in 0..len {
                let uri = uris.get_element(env, index)?;
                let uri = env.cast_local::<JString<'_>>(uri)?;
                if !uri.is_null() {
                    out.push(uri.try_to_string(env)?);
                }
                // One local reference at a time, however long the list.
                env.delete_local_ref(uri);
            }
            Ok(Some(ViewRead::Uris(out)))
        }),
        ClipSource::UriBytes | ClipSource::Identity => ViewRead::Stopped { read: 0 },
    }
}

/// The bytes behind the first URI of the drop the view holds under `key`,
/// read through its content resolver on the calling thread as the read under
/// `ticket`, which `cancelDropRead` unblocks.
#[cfg(target_os = "android")]
fn read_bytes(view: &JavaView, key: i64, ticket: NonZeroU64, limits: TransferLimits) -> ViewRead {
    view_read(view, limits, |env, target, limit, count| {
        let bytes = env
            .call_method(
                target,
                jni_str!("readDropBytes"),
                jni_sig!("(JJJ[J)[B"),
                &[
                    JValue::Long(key),
                    JValue::Long(ticket.get().cast_signed()),
                    JValue::Long(limit),
                    JValue::Object(count),
                ],
            )?
            .l()?;
        byte_array(env, bytes)
    })
}

/// One of `FluiView`'s reads of a held drop: `read` calls it on the view with
/// the limit and the array it counts into, and answers what it returned, or
/// `None` when it stopped, which is answered with what it counted. A failed
/// call has nothing to read.
#[cfg(target_os = "android")]
fn view_read(
    view: &JavaView,
    limits: TransferLimits,
    read: impl FnOnce(
        &mut Env<'_>,
        &JObject<'_>,
        i64,
        &JLongArray<'_>,
    ) -> jni::errors::Result<Option<ViewRead>>,
) -> ViewRead {
    let Some(target) = view.view() else {
        return ViewRead::Stopped { read: 0 };
    };
    let limit = i64::try_from(limits.max_bytes).unwrap_or(i64::MAX);
    let answered = view.attached(|env| {
        let count = env.new_long_array(1)?;
        let value = read(env, target.as_ref(), limit, &count)?;
        let mut counted = [0_i64];
        count.get_region(env, 0, &mut counted)?;
        Ok((value, u64::try_from(counted[0]).unwrap_or(0)))
    });
    match answered {
        Ok((Some(value), _)) => value,
        Ok((None, read)) => ViewRead::Stopped { read },
        Err(_) => ViewRead::Stopped { read: 0 },
    }
}

#[cfg(target_os = "android")]
fn byte_array(env: &mut Env<'_>, bytes: JObject<'_>) -> jni::errors::Result<Option<ViewRead>> {
    if bytes.is_null() {
        return Ok(None);
    }
    let bytes = env.cast_local::<JByteArray<'_>>(bytes)?;
    Ok(Some(ViewRead::Bytes(env.convert_byte_array(&bytes)?)))
}

/// FLUI's drag running as a system drag.
#[cfg(target_os = "android")]
struct Running {
    allowed: TransferActions,
    on_end: OsDragEndHook,
}

/// A window's system drag source (see the module doc).
#[cfg(target_os = "android")]
pub(crate) struct AndroidDragSource {
    view: Arc<JavaView>,
    /// `View.startDragAndDrop`, which the device has from API 24.
    start_drag: Option<Since<DragSource>>,
    running: RefCell<Option<Running>>,
}

#[cfg(target_os = "android")]
impl std::fmt::Debug for AndroidDragSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AndroidDragSource").finish_non_exhaustive()
    }
}

#[cfg(target_os = "android")]
impl AndroidDragSource {
    fn new(view: Arc<JavaView>, api: AndroidApi) -> Self {
        Self {
            view,
            start_drag: api.since::<DragSource>(),
            running: RefCell::new(None),
        }
    }
}

#[cfg(target_os = "android")]
impl Drop for AndroidDragSource {
    fn drop(&mut self) {
        let running = self.running.get_mut().take();
        contain_owner_callback(|| drop(running));
    }
}

#[cfg(target_os = "android")]
impl ActivityDragSource for AndroidDragSource {
    /// The system drag ended: `result` is whether a target took it. Owner
    /// thread.
    fn finish(&self, result: bool) {
        let Some(Running { allowed, on_end }) = self.running.borrow_mut().take() else {
            return;
        };
        let own_drop = self.view.transfer().take_own_drop();
        self.view.transfer().set_own(None);
        let end = source_end(result, own_drop, allowed);
        contain_owner_callback(|| on_end(end));
    }

    /// The window closed: a running drag ends cancelled. Owner thread.
    fn retire(&self) {
        if let Some(Running { on_end, .. }) = self.running.borrow_mut().take() {
            self.view.transfer().set_own(None);
            contain_owner_callback(|| on_end(flui_platform::transfer::drag::OsDragEnd::Cancelled));
        }
    }
}

/// Serve representation `index` through `provider`, containing a panic.
#[cfg(target_os = "android")]
fn serve(
    provider: &mut flui_platform::transfer::drag::OsDragProvider,
    index: RepresentationIndex,
) -> Option<TransferPayload> {
    catch(|| provider(index).ok()).unwrap_or_else(|failure| {
        // Discarded, contained, before the diagnostic (ADR-0281).
        drop(failure);
        contain_owner_callback(|| {
            tracing::error!(target: "flui_native::android", "a drag's provider panicked");
        });
        None
    })
}

#[cfg(target_os = "android")]
fn string_array<'local>(
    env: &mut Env<'local>,
    values: &[String],
) -> jni::errors::Result<JObjectArray<'local>> {
    let array = env.new_object_array(
        i32::try_from(values.len()).unwrap_or(i32::MAX),
        jni_str!("java/lang/String"),
        JObject::null(),
    )?;
    for (index, value) in values.iter().enumerate() {
        let value = env.new_string(value)?;
        array.set_element(env, index, &value)?;
    }
    Ok(array)
}

#[cfg(target_os = "android")]
fn nullable<'local>(
    env: &mut Env<'local>,
    value: Option<&str>,
) -> jni::errors::Result<JString<'local>> {
    match value {
        Some(value) => env.new_string(value),
        None => Ok(JString::null()),
    }
}

#[cfg(target_os = "android")]
impl PlatformDragSource for AndroidDragSource {
    fn start_timing(&self) -> OsDragStart {
        crate::input::availability::DESKTOP_DRAG_START
    }

    fn start(&self, request: OsDragRequest) -> Result<(), DragError> {
        // A device whose Android cannot start a drag never will; a view not
        // ready yet, or one running a drag, may later.
        let refused = if self.start_drag.is_none() {
            Some(UnsupportedReason::NotOnThisDevice)
        } else if !self.view.is_ready() || self.running.borrow().is_some() {
            Some(UnsupportedReason::Unavailable)
        } else {
            None
        };
        let OsDragParts {
            terms,
            mut provider,
            on_end,
            ..
        } = request.into_parts();
        if let Some(reason) = refused {
            contain_owner_callback(|| drop(provider));
            contain_owner_callback(|| drop(on_end));
            return Err(Unsupported::new(reason).into());
        }
        let (key, allowed) = (terms.key(), terms.allowed());
        let payloads: Vec<Option<TransferPayload>> = terms
            .indexed()
            .map(|(index, _)| serve(&mut provider, index))
            .collect();
        contain_owner_callback(|| drop(provider));
        let parts = clip_parts(terms.representations(), &payloads);
        if self.running.borrow().is_some() {
            contain_owner_callback(|| drop(on_end));
            return Err(Unsupported::new(UnsupportedReason::Unavailable).into());
        }
        *self.running.borrow_mut() = Some(Running { allowed, on_end });
        self.view.transfer().set_own(Some(allowed));
        let session = match key.representation().format {
            flui_platform::transfer::data::TransferFormat::Custom { mime } => {
                mime.as_str().to_owned()
            }
            _ => String::new(),
        };
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a shadow of a few hundred pixels fits an i32"
        )]
        let shadow = (SHADOW * self.view.scale().get()).round() as i32;
        // A drag the view could not start ends as one no target took.
        let refused = |view: &JavaView| view.push_event(ViewEvent::DragEnded { result: false });
        self.view.post_or(move |env, view| {
            let label = env.new_string("FLUI")?;
            let mime_types = string_array(env, &parts.mime_types)?;
            let text = nullable(env, parts.text.as_deref())?;
            let html = nullable(env, parts.html.as_deref())?;
            let uris = string_array(env, &parts.uris)?;
            let session = env.new_string(&session)?;
            let started = env
                .call_method(
                    view,
                    jni_str!("startDrag"),
                    jni_sig!(
                        "(Ljava/lang/String;[Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;[Ljava/lang/String;IIILjava/lang/String;)Z"
                    ),
                    &[
                        JValue::Object(&label),
                        JValue::Object(&mime_types),
                        JValue::Object(&text),
                        JValue::Object(&html),
                        JValue::Object(&uris),
                        JValue::Int(parts.flags()),
                        JValue::Int(shadow),
                        JValue::Int(shadow),
                        JValue::Object(&session),
                    ],
                )?
                .z()?;
            tracing::info!(target: "flui_native::android", started, "startDragAndDrop answered");
            Ok(started)
        }, refused);
        Ok(())
    }
}
