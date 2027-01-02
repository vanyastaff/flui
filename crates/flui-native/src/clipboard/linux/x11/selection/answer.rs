//! Answering another client's request for a selection.
//!
//! A `SelectionRequest` for `TARGETS`, `TIMESTAMP`, a text form, a type the
//! write carries beside its text or a `MULTIPLE` of them (the `request`
//! module) is answered by writing the requestor's properties and sending it
//! `SelectionNotify`; anything else, or a request older than the ownership,
//! is refused with property `None`. What is longer than one request goes
//! `INCR` (the `transfer` module). A request into the thread's own window is
//! never answered.
//!
//! A request answered in the step that heard it is answered before any later
//! event is handled. One for the primary selection's text waits while the
//! thread asks the owner through the [`Notice`](super::super::command::Notice),
//! which wakes the owner's loop; at its turn the loop asks the application's
//! closure and sends the text back
//! ([`Command::Answer`](super::super::command::Command::Answer)), and every
//! request waiting on that offer is answered with it, under a mark (the
//! `marks` module). While [`MAX_TRANSFERS`] transfers run, a request is
//! refused without asking the closure. One that waits past
//! [`TRANSFER_TIMEOUT`], or whose offer stopped being the selection, is
//! refused.

use flui_platform::ClipboardWrite;
use web_time::Instant;
use x11rb::errors::ReplyOrIdError;
use x11rb::protocol::xproto::{
    self, AtomEnum, ConnectionExt as _, EventMask, PropMode, SelectionNotifyEvent,
    SelectionRequestEvent,
};
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{CURRENT_TIME, NONE};

use super::super::command::{Generation, Name};
use super::own::{Content, Encodings};
use super::report::Diagnostic;
use super::representation::Representation;
use super::request::{Conversion, Request, Verdict, answered_in};
use super::transfer::{DeletionsHeard, NotHeard};
use super::{Phase, Selections};
use crate::clipboard::text::CONCEALED_HINT_VALUE;
use crate::host::{MAX_TRANSFERS, TRANSFER_TIMEOUT};

/// The most requests waiting on the owner thread for the primary
/// selection's text, counted with those whose decided answer waits for its
/// mark; more are refused.
pub(super) const MAX_ASKS: usize = 16;

/// A request for the primary selection's text, waiting on the owner
/// thread.
pub(super) struct Ask {
    pub(super) request: Request,
    pub(super) offer: Generation,
    pub(super) deadline: Instant,
}

impl Selections {
    /// Another client asks for a selection: each target it names is decided,
    /// and the request answered now, at the end of the step, or once the
    /// owner thread sends the text. A requestor whose window is gone is never
    /// answered: the window that holds its id next did not ask.
    pub(super) fn request(&mut self, event: &SelectionRequestEvent) -> Result<(), ReplyOrIdError> {
        // A request into the thread's own window would write its properties
        // (a mark's, a clock's, a read's destination): no client may, the
        // thread's own reads take the owned text without one, and nothing is
        // sent to the window for it either.
        if event.requestor == self.window {
            return Ok(());
        }
        let Some(name) = self.owned_since(event) else {
            return self.notify(event, NONE);
        };
        let asked = match self.conversions_of(event)? {
            Ok(asked) => asked,
            Err(NotHeard::Gone) => return Ok(()),
            Err(NotHeard::Refused) => return self.notify(event, NONE),
        };
        self.read_by(event.requestor);
        // The requestor's deletions are heard once for every text that goes
        // `INCR`.
        let mut heard: Option<Result<DeletionsHeard, NotHeard>> = None;
        let mut conversions = Vec::with_capacity(asked.len());
        for (target, property) in asked {
            let verdict = match self.convert(name, target) {
                // A pair that names no property has nowhere to be answered.
                _ if property == NONE => Verdict::Refused,
                TargetConversion::Now(verdict) => verdict,
                TargetConversion::Long(long) => {
                    let heard = match heard {
                        Some(heard) => heard,
                        None => *heard.insert(self.hear_transfers(event.requestor)?),
                    };
                    match heard {
                        Ok(heard) => Verdict::Incremental(long, heard),
                        Err(NotHeard::Gone) => return Ok(()),
                        Err(NotHeard::Refused) => Verdict::Refused,
                    }
                }
            };
            conversions.push(Conversion {
                target,
                property,
                verdict,
            });
        }
        let request = Request {
            event: *event,
            conversions,
        };
        if request.asks() {
            return self.ask(request);
        }
        if request.transfers() {
            self.pending.unmarked.push_back(request);
            return Ok(());
        }
        self.answer(request)
    }

    /// The selection `event` asks for, if the window owns it and has since
    /// the time `event` names.
    fn owned_since(&self, event: &SelectionRequestEvent) -> Option<Name> {
        let name = self.named(event.selection)?;
        let owned = self.selection(name).ownership.as_ref()?;
        let current = event.owner == self.window
            && (event.time == CURRENT_TIME || not_before(event.time, owned.time));
        current.then_some(name)
    }

    /// What `target` of selection `name` converts to.
    fn convert(&mut self, name: Name, target: xproto::Atom) -> TargetConversion {
        const REFUSED: TargetConversion = TargetConversion::Now(Verdict::Refused);
        let chunk = self.chunk;
        let (_, _, atoms, selection) = self.split(name);
        let Some(owned) = &selection.ownership else {
            return REFUSED;
        };
        let concealed = matches!(&owned.content, Content::Text(encodings) if encodings.concealed);
        if target == atoms.targets {
            let mut targets = vec![atoms.targets, atoms.timestamp, atoms.multiple, atoms.text];
            match &owned.content {
                Content::Text(encodings) => targets.extend(encodings.targets(atoms)),
                Content::Offered(_) => targets.extend(atoms.forms),
            }
            if concealed {
                targets.push(atoms.concealed_hint);
            }
            if name == Name::Clipboard {
                targets.push(atoms.save_targets);
            }
            return TargetConversion::Now(Verdict::Targets(targets));
        }
        if target == atoms.timestamp {
            return TargetConversion::Now(Verdict::Timestamp(owned.time));
        }
        if target == atoms.concealed_hint && concealed {
            return TargetConversion::Now(Verdict::ConcealedHint);
        }
        if target == atoms.save_targets && name == Name::Clipboard {
            return TargetConversion::Now(Verdict::SavesTargets);
        }
        match &owned.content {
            Content::Offered(_) => atoms
                .form_of(target)
                .map_or(REFUSED, |form| TargetConversion::Now(Verdict::Asked(form))),
            Content::Text(encodings) => match encodings.converted(atoms, target) {
                None => REFUSED,
                Some(whole) if whole.len <= chunk => TargetConversion::Now(Verdict::Whole(whole)),
                Some(long) => TargetConversion::Long(long),
            },
        }
    }

    /// Hear `requestor`'s property deletions, for the transfers its request
    /// is about to start.
    fn hear_transfers(
        &mut self,
        requestor: xproto::Window,
    ) -> Result<Result<DeletionsHeard, NotHeard>, ReplyOrIdError> {
        if !self.transfers_to(requestor) {
            return Ok(Err(NotHeard::Refused));
        }
        if self.asks.len() + self.pending.len() >= MAX_ASKS {
            self.diagnostics.push(Diagnostic::TransferPastAsks);
            return Ok(Err(NotHeard::Refused));
        }
        self.watch_deletions(requestor)
    }

    /// Ask the owner thread for the primary selection's text, which
    /// `request` waits for.
    fn ask(&mut self, request: Request) -> Result<(), ReplyOrIdError> {
        // An owner that is going never answers.
        let Some(offer) = self
            .primary
            .offered()
            .filter(|_| self.phase == Phase::Serving)
        else {
            return self.answer(request);
        };
        // With every transfer held, a long text could not be written: the
        // closure is not asked at all, so a requestor that holds the writers
        // and keeps asking costs the application no work.
        if self.transfers.len() >= MAX_TRANSFERS {
            self.diagnostics.push(Diagnostic::PrimaryPastWriters);
            return self.answer(request);
        }
        if self.asks.len() + self.pending.len() >= MAX_ASKS {
            self.diagnostics.push(Diagnostic::PrimaryPastAsks);
            return self.answer(request);
        }
        // The request outlives this step: its requestor's end has to be
        // heard, or the answer could reach a window that took its id.
        match self.watch(request.event.requestor)? {
            Ok(()) => {}
            Err(NotHeard::Gone) => return Ok(()),
            Err(NotHeard::Refused) => return self.answer(request),
        }
        // One ask covers every request waiting on the offer.
        let asked = self.asks.iter().any(|ask| ask.offer == offer);
        self.asks.push(Ask {
            request,
            offer,
            deadline: Instant::now() + TRANSFER_TIMEOUT,
        });
        if !asked {
            self.notice.ask(offer);
        }
        Ok(())
    }

    /// The owner thread answered `offer` with `text`: the requests that
    /// waited on it are answered with it, if it is still the selection, as
    /// the mark sent after them comes back. Text that goes `INCR` needs its
    /// requestor's property deletions heard first; a requestor gone by then
    /// is not answered.
    pub(super) fn answered(
        &mut self,
        offer: Generation,
        text: Option<String>,
    ) -> Result<(), ReplyOrIdError> {
        let (ready, waiting): (Vec<Ask>, Vec<Ask>) = std::mem::take(&mut self.asks)
            .into_iter()
            .partition(|ask| ask.offer == offer);
        self.asks = waiting;
        let encodings = text
            .filter(|_| self.primary.offered() == Some(offer))
            .map(|text| Encodings::new(ClipboardWrite::text(text)));
        'requests: for ask in ready {
            let mut request = ask.request;
            let mut heard: Option<Result<DeletionsHeard, NotHeard>> = None;
            for conversion in &mut request.conversions {
                let (Verdict::Asked(form), Some(encodings)) = (&conversion.verdict, &encodings)
                else {
                    continue;
                };
                let text = encodings.in_form(&self.atoms, *form);
                if text.len <= self.chunk {
                    conversion.verdict = Verdict::Whole(text);
                    continue;
                }
                let heard = match heard {
                    Some(heard) => heard,
                    None => *heard.insert(self.watch_deletions(request.event.requestor)?),
                };
                conversion.verdict = match heard {
                    Ok(heard) => Verdict::Incremental(text, heard),
                    Err(NotHeard::Gone) => continue 'requests,
                    Err(NotHeard::Refused) => Verdict::Refused,
                };
            }
            self.pending.unmarked.push_back(request);
        }
        Ok(())
    }

    /// The requests waiting on an offer that is no longer the primary
    /// selection are refused as the next mark comes back.
    pub(super) fn settle_asks(&mut self) {
        let current = self.primary.offered();
        self.refuse_asks(|ask| Some(ask.offer) != current);
    }

    /// The requests waiting on the owner thread that `refused` names are
    /// refused its text as the next mark comes back; whether there were any.
    pub(super) fn refuse_asks(&mut self, refused: impl Fn(&Ask) -> bool) -> bool {
        let (refused, kept): (Vec<Ask>, Vec<Ask>) = std::mem::take(&mut self.asks)
            .into_iter()
            .partition(refused);
        self.asks = kept;
        let any = !refused.is_empty();
        self.pending
            .unmarked
            .extend(refused.into_iter().map(|ask| ask.request));
        any
    }

    /// Write what each target of `request` is answered with, in order, and
    /// tell its requestor. A `MULTIPLE` is told of a refused target by `None`
    /// in place of both its atoms: ICCCM §2.6.2 replaces the target, and
    /// toolkits read the property.
    pub(super) fn answer(&mut self, request: Request) -> Result<(), ReplyOrIdError> {
        let Request { event, conversions } = request;
        let mut pairs = Vec::with_capacity(2 * conversions.len());
        let mut refused = false;
        for conversion in conversions {
            let Conversion {
                target, property, ..
            } = conversion;
            if self.write(event.requestor, conversion)? {
                pairs.extend([target, property]);
            } else {
                refused = true;
                pairs.extend([NONE, NONE]);
            }
        }
        let property = answered_in(&event);
        if !refused {
            return self.notify(&event, property);
        }
        if event.target != self.atoms.multiple {
            return self.notify(&event, NONE);
        }
        self.connection.change_property32(
            PropMode::REPLACE,
            event.requestor,
            property,
            self.atoms.atom_pair,
            &pairs,
        )?;
        self.notify(&event, property)
    }

    /// Write `conversion` into its property of `requestor`'s window; `false`
    /// when it is refused.
    fn write(
        &mut self,
        requestor: xproto::Window,
        conversion: Conversion,
    ) -> Result<bool, ReplyOrIdError> {
        let Conversion {
            property, verdict, ..
        } = conversion;
        let replace = |kind, atoms: &[u32]| {
            self.connection
                .change_property32(PropMode::REPLACE, requestor, property, kind, atoms)
        };
        match verdict {
            Verdict::Targets(targets) => {
                replace(AtomEnum::ATOM.into(), &targets)?;
            }
            Verdict::Timestamp(time) => {
                replace(AtomEnum::INTEGER.into(), &[time])?;
            }
            Verdict::SavesTargets => {
                replace(self.atoms.null, &[])?;
            }
            Verdict::ConcealedHint => {
                self.connection.change_property8(
                    PropMode::REPLACE,
                    requestor,
                    property,
                    self.atoms.concealed_hint,
                    CONCEALED_HINT_VALUE,
                )?;
            }
            Verdict::Whole(whole) => {
                let (bytes, _) = whole.body.chunk(0, whole.len);
                self.connection.change_property8(
                    PropMode::REPLACE,
                    requestor,
                    property,
                    whole.kind,
                    &bytes,
                )?;
            }
            Verdict::Incremental(long, heard) => {
                if let Err(refused) = self.start_transfer(requestor, property, long, heard)? {
                    self.diagnostics.push(Diagnostic::Transfer(refused));
                    return Ok(false);
                }
            }
            Verdict::Asked(_) | Verdict::Refused => return Ok(false),
        }
        Ok(true)
    }

    /// Tell `request`'s requestor its answer is in `property`, or with
    /// `NONE` that it is refused.
    fn notify(
        &self,
        request: &SelectionRequestEvent,
        property: xproto::Atom,
    ) -> Result<(), ReplyOrIdError> {
        let notify = SelectionNotifyEvent {
            response_type: xproto::SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: request.time,
            requestor: request.requestor,
            selection: request.selection,
            target: request.target,
            property,
        };
        self.connection
            .send_event(false, request.requestor, EventMask::NO_EVENT, notify)?;
        Ok(())
    }
}

/// What a target converts to, before its requestor is heard.
enum TargetConversion {
    /// Decided.
    Now(Verdict),
    /// A representation longer than one request: it goes `INCR` once the
    /// requestor's property deletions are heard.
    Long(Representation),
}

/// Whether server time `time` is no earlier than `since`, across the
/// 32-bit millisecond clock's wrap every 49.7 days: the later of two
/// times is the one less than half the clock ahead.
pub(super) fn not_before(time: xproto::Timestamp, since: xproto::Timestamp) -> bool {
    time.wrapping_sub(since) < 1 << 31
}
