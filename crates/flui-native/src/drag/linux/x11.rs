//! XDND on the native X11 host's windows, as targets and as sources (XDND
//! version 5, ADR-0312, ADR-0211).
//!
//! [`X11Drag`] is the platform's one [`DragTransport`] and the loop's
//! `LoopDrag`: the loop hands it every event before the input hears it, and
//! a window tells it as it opens and closes. A window that opens is marked
//! `XdndAware`, so a source anywhere on the display (a file manager, a
//! browser, another FLUI application) offers it its drags:
//!
//! - **Entering.** `XdndEnter` names the source's window and the types it
//!   offers, the first three in the message, the rest in its `XdndTypeList`.
//!   The offer is minted at the first `XdndPosition`, which carries the
//!   pointer and the action the source proposes, so the window hears
//!   `Entered` with both.
//! - **Hovering.** Each `XdndPosition` is answered `XdndStatus` from the
//!   feedback the window's target last cached, as the other hosts answer
//!   their OS's hover queries, and asks for every movement (an empty
//!   rectangle), so a change of feedback reaches the source at the next
//!   one.
//! - **Dropping.** `XdndDrop` resolves the action from the cached feedback;
//!   a refusal answers `XdndFinished` at once and the window hears `Exited`.
//!   An accepted drop keeps the offer until the target concludes it, which
//!   answers `XdndFinished` with the action, or as not taken when the target
//!   went without the data it asked for.
//! - **Losing the source.** From the enter until the hover ends and every
//!   offer of it is concluded, the source's window is selected for its end
//!   ([`PeerInterest::DropSource`]): a source that crashes, or destroys its
//!   drag's window without `XdndLeave`, tells nothing else. Its `DestroyNotify`
//!   ends the hover as if it left, and a dropped offer of it answers every
//!   request [`TransferError::SourceGone`] until the target concludes it. A
//!   source gone before its window is heard is told by the refusal, and one
//!   whose `XdndSelection` nobody owns at its enter is taken as gone too.
//! - **Fetching.** A request converts `XdndSelection` to the
//!   representation's type at the drag's last time, into a window made for
//!   that fetch alone and destroyed as it ends, so an answer a source writes
//!   late reaches no later fetch. It is read on the owner thread as the
//!   loop hands over the `SelectionNotify`, `INCR` a chunk at a time. At
//!   most [`MAX_TRANSFERS`] run at once, more wait their turn; each is held to
//!   its request's limit and gets [`TRANSFER_TIMEOUT`] between answers,
//!   which the loop wakes for, rung when a request from another thread
//!   starts a fetch.
//!
//! A window is a source too: its drag source runs the runtime's OS session
//! over XDND from the window ([`source`]).
//!
//! No method dispatches with the transfer's state locked, and no completer
//! is completed under it: a window's handler, which may ask for the payload
//! or conclude the drop at once, and a request's waker run with nothing of
//! the transfer held.
//!
//! What the protocol decides with no server call (the messages, the
//! actions, which types offer which representations and what their bytes
//! carry) is [`model`], checked with no X server.

#![forbid(unsafe_code)]

#[cfg(test)]
mod tests;

mod source;

pub(crate) use source::X11DragSource;

use std::collections::VecDeque;

use rustc_hash::FxHashMap;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use flui_foundation::DataTransferId;
use flui_foundation::geometry::Point;
use flui_foundation::panic::{CaughtPanic, FirstPanic, catch};
use flui_platform::transfer::drag::PlatformDragSource;
use flui_platform::transfer::{
    DataTransferOffer, DragTransport, DropConclusion, DropFeedback, RepresentationDescriptor,
    RepresentationIndex, TransferActions, TransferCompleter, TransferError, TransferLimits,
    TransferPayload, TransferRequest,
};
use flui_platform::{DragDropEvent, PlatformInput};
use web_time::Instant;
use x11rb::connection::Connection as _;
use x11rb::errors::{ConnectionError, ReplyError, ReplyOrIdError};
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    self, AtomEnum, ClientMessageEvent, ConnectionExt as _, CreateWindowAux, EventMask, PropMode,
    Property, PropertyNotifyEvent, SelectionNotifyEvent, WindowClass,
};
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{COPY_FROM_PARENT, CURRENT_TIME, NONE};

use crate::drag::offers::{
    Kind, MAX_OFFERED_TYPES, MAX_TYPE_LEN, OfferTable, representations, too_large,
};
use crate::host::{MAX_TRANSFERS, MAX_WAITING_TRANSFERS, TRANSFER_TIMEOUT};
use crate::owner::linux::x11::{
    InputTarget, LoopDrag, PeerHeard, PeerInterest, PeerSelect, PeerWindows, WindowRef,
    X11Connection,
};
use model::{Message, MessageAtoms};

/// The most bytes an `INCR` fetch reserves on its announcement.
const RESERVED: usize = 4 * 1024 * 1024;

/// The most atom names the transfer keeps, of the types sources offered.
const MAX_NAMES: usize = 1024;

/// The longest type name read as a type ([`MAX_TYPE_LEN`]): a longer name
/// offers nothing, and no name held or compared is longer.
const MAX_NAME_LEN: usize = MAX_TYPE_LEN;

/// The most actions read of a source's `XdndActionList`.
const MAX_ACTIONS: u32 = 16;

/// The protocol, its actions and its types, with no server call: plain
/// functions over atoms and bytes.
pub(crate) mod model {
    use std::rc::Rc;

    use flui_platform::transfer::TransferActions;
    use web_time::Instant;
    use x11rb::NONE;
    use x11rb::protocol::xproto::{Atom, Timestamp, Window};

    /// The XDND version the windows speak, which `XdndAware` names.
    pub(crate) const VERSION: u32 = 5;

    /// The oldest source answered: version 3 is the first whose drop names
    /// the time `XdndSelection` is converted at, and every toolkit speaks
    /// at least that.
    pub(crate) const OLDEST: u32 = 3;

    /// The first version whose `XdndFinished` says whether the target took the drop: a source of an
    /// older one takes every drop for done.
    const TELLS_FAILURE: u32 = 5;

    /// What a drag of a source speaking `version` permits, having asked for `asked`. A source that
    /// cannot hear that a drop failed would delete what its target never got, so its move is a copy
    /// here, which XDND lets a target answer any drag with.
    pub(crate) fn permitted(asked: TransferActions, version: u32) -> TransferActions {
        if version >= TELLS_FAILURE || !asked.contains(TransferActions::MOVE) {
            return asked;
        }
        TransferActions::COPY | (asked & TransferActions::LINK)
    }

    /// The message atoms a target reads.
    #[derive(Debug, Clone, Copy)]
    pub(crate) struct MessageAtoms {
        pub(crate) enter: Atom,
        pub(crate) position: Atom,
        pub(crate) leave: Atom,
        pub(crate) drop: Atom,
    }

    /// A message a source sends its target.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(crate) enum Message {
        /// A drag entered: the source's version, whether it lists its types
        /// in `XdndTypeList`, and the first three types.
        Enter {
            source: Window,
            version: u32,
            listed: bool,
            types: Vec<Atom>,
        },
        /// The pointer is at `root` (on the root window) at `time`, and the
        /// source proposes `action`.
        Position {
            source: Window,
            root: (i16, i16),
            time: Timestamp,
            action: Atom,
        },
        /// The drag left, or the source gave up.
        Leave { source: Window },
        /// The user dropped at `time`.
        Drop { source: Window, time: Timestamp },
    }

    impl Message {
        /// The message a client message of `kind` carries; `None` for any
        /// other.
        pub(crate) fn read(kind: Atom, data: [u32; 5], atoms: &MessageAtoms) -> Option<Self> {
            let source = data[0];
            if kind == atoms.enter {
                Some(Self::Enter {
                    source,
                    version: data[1] >> 24,
                    listed: data[1] & 1 != 0,
                    types: data[2..]
                        .iter()
                        .copied()
                        .filter(|&atom| atom != NONE)
                        .collect(),
                })
            } else if kind == atoms.position {
                // The root position is two 16-bit coordinates, x high.
                let [x_high, x_low, y_high, y_low] = data[2].to_be_bytes();
                Some(Self::Position {
                    source,
                    root: (
                        i16::from_be_bytes([x_high, x_low]),
                        i16::from_be_bytes([y_high, y_low]),
                    ),
                    time: data[3],
                    action: data[4],
                })
            } else if kind == atoms.leave {
                Some(Self::Leave { source })
            } else if kind == atoms.drop {
                Some(Self::Drop {
                    source,
                    time: data[2],
                })
            } else {
                None
            }
        }
    }

    /// `XdndStatus`'s data: `target` accepts with `action`, or refuses, and
    /// asks for every movement (no rectangle to stay quiet in), so a change
    /// of its answer reaches the source at the next one.
    pub(crate) fn status(target: Window, action: Option<Atom>) -> [u32; 5] {
        const ACCEPTS: u32 = 1;
        const EVERY_MOVEMENT: u32 = 1 << 1;
        let flags = if action.is_some() { ACCEPTS } else { 0 } | EVERY_MOVEMENT;
        [target, flags, 0, 0, action.unwrap_or(NONE)]
    }

    /// `XdndFinished`'s data: `target` took the drop with `action`, or did
    /// not take it.
    pub(crate) fn finished(target: Window, action: Option<Atom>) -> [u32; 5] {
        [
            target,
            u32::from(action.is_some()),
            action.unwrap_or(NONE),
            0,
            0,
        ]
    }

    /// The action atoms.
    #[derive(Debug, Clone, Copy)]
    pub(crate) struct ActionAtoms {
        pub(crate) copy: Atom,
        pub(crate) move_: Atom,
        pub(crate) link: Atom,
        pub(crate) ask: Atom,
    }

    impl ActionAtoms {
        /// The actions `action` permits: copy, move or link as named;
        /// `XdndActionAsk` and `XdndActionPrivate`, which name none, and an
        /// unknown atom permit nothing ([`Self::is_ask`] tells the source's
        /// list is to be read).
        pub(crate) fn actions_of(&self, action: Atom) -> TransferActions {
            if action == self.copy {
                TransferActions::COPY
            } else if action == self.move_ {
                TransferActions::MOVE
            } else if action == self.link {
                TransferActions::LINK
            } else {
                TransferActions::empty()
            }
        }

        /// Whether `action` asks the user, with the choices in the source's
        /// `XdndActionList`.
        pub(crate) fn is_ask(&self, action: Atom) -> bool {
            action == self.ask
        }

        /// The atom of one resolved action.
        pub(crate) fn atom_of(&self, action: TransferActions) -> Atom {
            if action == TransferActions::MOVE {
                self.move_
            } else if action == TransferActions::LINK {
                self.link
            } else {
                self.copy
            }
        }
    }

    /// `XdndEnter`'s data from `source`, speaking `version` (the lower of
    /// [`VERSION`] and the target's, as XDND asks) and offering `types`: the
    /// first three in the message, all of them in `XdndTypeList` when there
    /// are more.
    pub(crate) fn enter(source: Window, version: u32, types: &[Atom]) -> [u32; 5] {
        let listed = types.len() > 3;
        let mut inline = [NONE; 3];
        for (slot, atom) in inline.iter_mut().zip(types) {
            *slot = *atom;
        }
        [
            source,
            (version << 24) | u32::from(listed),
            inline[0],
            inline[1],
            inline[2],
        ]
    }

    /// `XdndPosition`'s data: the pointer at `root` on the root window at
    /// `time`, proposing `action`.
    pub(crate) fn position(
        source: Window,
        root: (i16, i16),
        time: Timestamp,
        action: Atom,
    ) -> [u32; 5] {
        let [x_high, x_low] = root.0.to_be_bytes();
        let [y_high, y_low] = root.1.to_be_bytes();
        [
            source,
            0,
            u32::from_be_bytes([x_high, x_low, y_high, y_low]),
            time,
            action,
        ]
    }

    /// `XdndLeave`'s data.
    pub(crate) fn leave(source: Window) -> [u32; 5] {
        [source, 0, 0, 0, 0]
    }

    /// `XdndDrop`'s data: the drop at `time`, which the target converts
    /// `XdndSelection` at.
    pub(crate) fn drop_at(source: Window, time: Timestamp) -> [u32; 5] {
        [source, 0, time, 0, 0]
    }

    /// The message atoms a source reads.
    #[derive(Debug, Clone, Copy)]
    pub(crate) struct ReplyAtoms {
        pub(crate) status: Atom,
        pub(crate) finished: Atom,
    }

    /// A message a target sends its source.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum Reply {
        /// `target` accepts the drag with `action`, or refuses it (`None`).
        Status {
            target: Window,
            action: Option<Atom>,
        },
        /// `target` is done with the drop. A version 5 target says whether
        /// it took it (`Some`, with its action) or not (`None`); an older
        /// one says nothing, which reads as taken with no action named
        /// (`Some(NONE)`).
        Finished {
            target: Window,
            action: Option<Atom>,
        },
    }

    impl Reply {
        /// The reply a client message of `kind` carries from a target that
        /// speaks `version`; `None` for any other message.
        pub(crate) fn read(
            kind: Atom,
            data: [u32; 5],
            version: u32,
            atoms: &ReplyAtoms,
        ) -> Option<Self> {
            let target = data[0];
            if kind == atoms.status {
                let accepts = data[1] & 1 != 0;
                Some(Self::Status {
                    target,
                    action: accepts.then_some(data[4]),
                })
            } else if kind == atoms.finished {
                let action = if version < 5 {
                    Some(NONE)
                } else {
                    (data[1] & 1 != 0).then_some(data[2])
                };
                Some(Self::Finished { target, action })
            } else {
                None
            }
        }
    }

    /// The most `INCR` answers a session writes at once; a conversion past
    /// them is refused.
    pub(crate) const MAX_INCR_WRITES: usize = 4;

    /// The most payload bytes the `INCR` answers of a session hold at once,
    /// each payload counted once however many answers share it; an answer
    /// past them is refused.
    pub(crate) const MAX_INCR_BYTES: usize = 64 * 1024 * 1024;

    /// The length an `INCR` answer of `len` bytes announces, in the one
    /// 32-bit word ICCCM gives it; `None` for a payload no announcement can
    /// name.
    #[must_use]
    pub(crate) fn announced(len: usize) -> Option<u32> {
        u32::try_from(len).ok()
    }

    /// One answer written `INCR` (ICCCM §2.7.2): announced in `property` of
    /// `requestor`, then a chunk each time the requestor deletes the
    /// property, then the empty chunk that ends it. It holds its payload,
    /// the provider's own buffer moved behind an `Rc` with no copy made,
    /// shared with every other answer of the same bytes as the same type
    /// ([`IncrWrites::shared`]), and the deadline by which the requestor
    /// takes the next chunk.
    #[derive(Debug)]
    pub(crate) struct IncrWrite {
        requestor: Window,
        property: Atom,
        target: Atom,
        bytes: Rc<Vec<u8>>,
        /// The byte the next chunk starts at.
        written: usize,
        /// Whether the empty chunk that ends it is written.
        ended: bool,
        deadline: Instant,
    }

    impl IncrWrite {
        /// The answer of `bytes` as `target`, into `property` of
        /// `requestor`, whose first deletion is due by `deadline`; `None`
        /// when [`announced`] cannot name its length.
        #[must_use]
        pub(crate) fn try_new(
            requestor: Window,
            property: Atom,
            target: Atom,
            bytes: Rc<Vec<u8>>,
            deadline: Instant,
        ) -> Option<Self> {
            announced(bytes.len())?;
            Some(Self {
                requestor,
                property,
                target,
                bytes,
                written: 0,
                ended: false,
                deadline,
            })
        }

        /// The announcement's one word.
        #[must_use]
        pub(crate) fn announcement(&self) -> u32 {
            announced(self.bytes.len())
                .expect("BUG: an INCR write is made only of a length it can announce")
        }

        /// The type every chunk is written as.
        #[must_use]
        pub(crate) fn target(&self) -> Atom {
            self.target
        }

        /// Whether the empty chunk that ends it is written: nothing more is
        /// owed the requestor.
        #[must_use]
        pub(crate) fn ended(&self) -> bool {
            self.ended
        }

        /// The chunk the requestor's deletion asks for, at most `room`
        /// bytes and at least one, the next deletion due by `deadline`; the
        /// empty chunk once every byte went, which ends it; `None` past
        /// that.
        pub(crate) fn next_chunk(&mut self, room: usize, deadline: Instant) -> Option<&[u8]> {
            if self.ended {
                return None;
            }
            let start = self.written;
            let end = start.saturating_add(room.max(1)).min(self.bytes.len());
            self.written = end;
            self.ended = start == end;
            self.deadline = deadline;
            Some(&self.bytes[start..end])
        }
    }

    /// The `INCR` answers a session writes: at most [`MAX_INCR_WRITES`],
    /// one for each requestor's property.
    #[derive(Debug, Default)]
    pub(crate) struct IncrWrites {
        writes: Vec<IncrWrite>,
    }

    impl IncrWrites {
        /// The payload an answer already holds of `bytes` as `target`, to
        /// share instead of holding a second copy.
        #[must_use]
        pub(crate) fn shared(&self, target: Atom, bytes: &[u8]) -> Option<Rc<Vec<u8>>> {
            self.writes
                .iter()
                .find(|write| write.target == target && write.bytes.as_slice() == bytes)
                .map(|write| Rc::clone(&write.bytes))
        }

        /// The payload bytes the answers hold, each shared payload once.
        #[cfg(test)]
        #[must_use]
        pub(crate) fn held_bytes(&self) -> usize {
            self.held_bytes_but(None)
        }

        /// The payload bytes the answers but the one into `property` of
        /// `requestor`, if given, hold, each shared payload once.
        fn held_bytes_but(&self, but: Option<(Window, Atom)>) -> usize {
            let mut payloads: Vec<&Rc<Vec<u8>>> = Vec::with_capacity(self.writes.len());
            for write in &self.writes {
                if but == Some((write.requestor, write.property)) {
                    continue;
                }
                if !payloads.iter().any(|held| Rc::ptr_eq(held, &write.bytes)) {
                    payloads.push(&write.bytes);
                }
            }
            payloads
                .into_iter()
                .fold(0_usize, |sum, payload| sum.saturating_add(payload.len()))
        }

        /// Whether an answer of `len` bytes into `property` of `requestor`
        /// would be taken on, in place of the answer there: its length
        /// announced, fewer than [`MAX_INCR_WRITES`] others running, and,
        /// unless it `shares` a payload another answer holds, room for it
        /// within [`MAX_INCR_BYTES`]. Asked before the payload is moved into
        /// an answer, so a refused one is never held twice.
        #[must_use]
        pub(crate) fn admits(
            &self,
            requestor: Window,
            property: Atom,
            len: usize,
            shares: bool,
        ) -> bool {
            let others = self
                .writes
                .iter()
                .filter(|known| known.requestor != requestor || known.property != property)
                .count();
            announced(len).is_some()
                && others < MAX_INCR_WRITES
                && (shares
                    || self
                        .held_bytes_but(Some((requestor, property)))
                        .saturating_add(len)
                        <= MAX_INCR_BYTES)
        }

        /// Take `write` on in place of an earlier answer into the same
        /// property, which a new conversion replaces.
        ///
        /// # Errors
        ///
        /// `write` itself, handed back when [`Self::admits`] refuses it.
        pub(crate) fn admit(&mut self, write: IncrWrite) -> Result<(), IncrWrite> {
            let shares = self.writes.iter().any(|known| {
                (known.requestor != write.requestor || known.property != write.property)
                    && Rc::ptr_eq(&known.bytes, &write.bytes)
            });
            if !self.admits(write.requestor, write.property, write.bytes.len(), shares) {
                return Err(write);
            }
            self.writes.retain(|known| {
                known.requestor != write.requestor || known.property != write.property
            });
            self.writes.push(write);
            Ok(())
        }
        /// The answer a deletion of `property` on `requestor` asks the next
        /// chunk of.
        pub(crate) fn get_mut(
            &mut self,
            requestor: Window,
            property: Atom,
        ) -> Option<&mut IncrWrite> {
            self.writes
                .iter_mut()
                .find(|write| write.requestor == requestor && write.property == property)
        }

        /// Let go of the answer into `property` on `requestor`.
        pub(crate) fn retire(&mut self, requestor: Window, property: Atom) -> Option<IncrWrite> {
            let at = self
                .writes
                .iter()
                .position(|write| write.requestor == requestor && write.property == property)?;
            Some(self.writes.swap_remove(at))
        }

        /// Let go of every answer to `requestor`, a window that is gone:
        /// how many there were.
        pub(crate) fn retire_window(&mut self, requestor: Window) -> usize {
            let before = self.writes.len();
            self.writes.retain(|write| write.requestor != requestor);
            before - self.writes.len()
        }

        /// Let go of every answer whose requestor took no chunk by `now`:
        /// the requestors they were written to, each once.
        pub(crate) fn expire(&mut self, now: Instant) -> Vec<Window> {
            let mut expired = Vec::new();
            self.writes.retain(|write| {
                let due = write.deadline <= now;
                if due {
                    expired.push(write.requestor);
                }
                !due
            });
            expired.sort_unstable();
            expired.dedup();
            expired
        }

        /// Let go of every answer: the requestors they were written to,
        /// each once.
        pub(crate) fn abandon(&mut self) -> Vec<Window> {
            let mut requestors: Vec<Window> =
                self.writes.drain(..).map(|write| write.requestor).collect();
            requestors.sort_unstable();
            requestors.dedup();
            requestors
        }

        /// Whether an answer to `requestor` is still written.
        #[must_use]
        pub(crate) fn writes_to(&self, requestor: Window) -> bool {
            self.writes.iter().any(|write| write.requestor == requestor)
        }

        /// The earliest deadline of an answer.
        #[must_use]
        pub(crate) fn deadline(&self) -> Option<Instant> {
            self.writes.iter().map(|write| write.deadline).min()
        }
    }
}

/// The atoms the transfer speaks.
#[derive(Debug, Clone, Copy)]
struct Atoms {
    aware: xproto::Atom,
    status: xproto::Atom,
    finished: xproto::Atom,
    selection: xproto::Atom,
    type_list: xproto::Atom,
    action_list: xproto::Atom,
    incr: xproto::Atom,
    messages: MessageAtoms,
    actions: model::ActionAtoms,
    /// The property a fetch's requestor window is converted into.
    property: xproto::Atom,
    /// `TARGETS`, which a target may convert the selection to first.
    targets: xproto::Atom,
}

impl Atoms {
    fn intern(connection: &X11Connection) -> Result<Self, crate::PlatformError> {
        const NAMES: [&[u8]; 17] = [
            b"XdndAware",
            b"XdndEnter",
            b"XdndPosition",
            b"XdndStatus",
            b"XdndLeave",
            b"XdndDrop",
            b"XdndFinished",
            b"XdndSelection",
            b"XdndTypeList",
            b"XdndActionList",
            b"XdndActionCopy",
            b"XdndActionMove",
            b"XdndActionLink",
            b"XdndActionAsk",
            b"INCR",
            b"FLUI_XDND",
            b"TARGETS",
        ];
        let failed = |error: &dyn std::fmt::Display| crate::PlatformError::Init {
            message: format!("cannot intern the XDND atoms: {error}"),
        };
        let xcb = connection.xcb();
        let cookies = NAMES
            .iter()
            .map(|name| xcb.intern_atom(false, name))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| failed(&error))?;
        let mut atoms = [0; NAMES.len()];
        for (atom, cookie) in atoms.iter_mut().zip(cookies) {
            *atom = cookie.reply().map_err(|error| failed(&error))?.atom;
        }
        let [
            aware,
            enter,
            position,
            status,
            leave,
            drop,
            finished,
            selection,
            type_list,
            action_list,
            copy,
            move_,
            link,
            ask,
            incr,
            property,
            targets,
        ] = atoms;
        Ok(Self {
            aware,
            status,
            finished,
            selection,
            type_list,
            action_list,
            incr,
            messages: MessageAtoms {
                enter,
                position,
                leave,
                drop,
            },
            actions: model::ActionAtoms {
                copy,
                move_,
                link,
                ask,
            },
            property,
            targets,
        })
    }
}

/// Where a drag over a window is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Entered, and no position told yet: no offer is minted.
    Entered,
    /// The window heard `Entered` for this offer.
    Over(DataTransferId),
    /// The target concluded the offer while the drag hovered: the drag is
    /// refused from then on, and the window hears nothing more of it.
    Concluded,
}

/// The drag over one of the windows: XDND runs one at a time on a display.
#[derive(Debug)]
struct Hover {
    source: xproto::Window,
    window: WindowRef,
    /// The X window the source named, which answers it: the window's own, or that of a popup of it.
    over: xproto::Window,
    /// The XDND version the source speaks.
    version: u32,
    /// The type each representation is converted to, by index.
    types: Arc<[(xproto::Atom, Kind)]>,
    phase: Phase,
    /// The actions the source's `XdndActionList` names, read once, for an
    /// `XdndActionAsk`.
    listed: Option<TransferActions>,
}

/// What hearing the source of a drag that entered found
/// (`X11Drag::watch_source`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SourceWatch {
    /// Its end is heard, or it is the platform's own window, which hears its
    /// own end.
    Watched,
    /// Its window is gone already.
    Destroyed,
    /// Nobody owns `XdndSelection`: the source went, or gave the drag up.
    Abandoned,
}

/// A live offer, hovering or dropped.
#[derive(Debug)]
struct Offer {
    /// The source's window; `None` once the server destroyed it, which
    /// answers no conversion and is sent no finish.
    source: Option<xproto::Window>,
    /// The X window the drag is over or was dropped on, a popup's included, which answers the
    /// source.
    window: xproto::Window,
    types: Arc<[(xproto::Atom, Kind)]>,
    feedback: DropFeedback,
    /// The actions the source permitted at the last position.
    allowed: TransferActions,
    /// The last position the window was told.
    position: Option<Point<f64>>,
    /// The time `XdndSelection` is converted at: the last position's, then
    /// the drop's.
    time: xproto::Timestamp,
    /// The action the drop took, once dropped.
    dropped: Option<TransferActions>,
}

/// A request for one representation.
#[derive(Debug)]
struct RepresentationRequest {
    id: DataTransferId,
    target: xproto::Atom,
    kind: Kind,
    time: xproto::Timestamp,
    limit: u64,
    completer: TransferCompleter,
}

/// A fetch converting into a requestor window of its own, destroyed as the
/// fetch ends: a source that answers late, or goes on writing chunks, writes
/// to no window, never into a later fetch.
#[derive(Debug)]
struct Fetch {
    requestor: xproto::Window,
    representation_request: RepresentationRequest,
    /// The bytes of an `INCR` transfer, once announced.
    incremental: Option<Vec<u8>>,
    deadline: Instant,
}

/// What a fetch's read of its property came to.
enum PropertyRead {
    /// The whole payload, or an `INCR` transfer's last (empty) chunk.
    Done(Vec<u8>),
    /// The owner goes `INCR`, announcing this many bytes.
    Incremental(usize),
    /// One `INCR` chunk.
    Chunk(Vec<u8>),
}

/// What the transfer's lock guards.
#[derive(Debug, Default)]
struct State {
    table: OfferTable,
    windows: FxHashMap<xproto::Window, InputTarget>,
    /// The windows whose popups are on the screen, by the X window of each popup: a drag over one is
    /// the window's (ADR-0536 §6).
    popups: FxHashMap<xproto::Window, WindowRef>,
    hover: Option<Hover>,
    offers: FxHashMap<DataTransferId, Offer>,
    /// The fetches converting, at most [`MAX_TRANSFERS`].
    fetches: Vec<Fetch>,
    /// Requests waiting for a fetch to end.
    waiting: VecDeque<RepresentationRequest>,
    /// What the server answered for each atom a source offered, at most
    /// [`MAX_NAMES`]: its name, or `None` for one it cannot name or names
    /// past [`MAX_NAME_LEN`], so a source repeating it costs no lookup.
    names: FxHashMap<xproto::Atom, Option<String>>,
    /// The sources whose hover ended or whose offer retired since the
    /// loop's last turn ended: at its end, on the owner thread, where the
    /// table of peer windows is, the drag stops hearing each that neither
    /// the hover nor a live offer still names ([`X11Drag::release_sources`]).
    released: Vec<xproto::Window>,
}

/// What a step leaves to do once the lock is let go: diagnostics to emit,
/// completers to resolve and an event for a window, and whether the loop
/// must wake.
#[derive(Default)]
struct After {
    notes: Vec<Note>,
    completions: Vec<(TransferCompleter, Result<TransferPayload, TransferError>)>,
    /// Whether the loop must wake: a fetch started, whose deadline it may not
    /// be waiting for, or a source is left to stop hearing ([`State::released`]).
    wake: bool,
    dispatch: Option<(InputTarget, DragDropEvent)>,
}

/// A diagnostic a step found with the lock held, emitted once it is let go:
/// a tracing subscriber is user code, and may reach the transfer again.
enum Note {
    /// A source older than [`model::OLDEST`] entered a window.
    OldSource(u32),
    /// A fetch's requestor could not be made or asked to convert; the fetch
    /// times out.
    Unopened(ConnectionError),
    /// A fetch's requestor could not be destroyed.
    Unclosed(ConnectionError),
    /// No X id was left for a fetch's requestor.
    NoId(ReplyOrIdError),
}

impl Note {
    fn emit(&self) {
        match self {
            Self::OldSource(version) => {
                tracing::debug!(
                    version,
                    "an XDND source older than version 3 is not answered"
                );
            }
            Self::Unopened(error) => {
                tracing::debug!(%error, "cannot ask the XDND source for its data");
            }
            Self::Unclosed(error) => {
                tracing::debug!(%error, "cannot destroy an XDND requestor");
            }
            Self::NoId(error) => tracing::debug!(%error, "no X id for an XDND requestor"),
        }
    }
}

impl After {
    fn gone(&mut self, completer: TransferCompleter) {
        self.completions
            .push((completer, Err(TransferError::SourceGone)));
    }

    /// `fetch` ended with `outcome`: its requestor goes.
    fn end(
        &mut self,
        wire: &Wire<'_>,
        fetch: Fetch,
        outcome: Result<TransferPayload, TransferError>,
    ) {
        if let Err(error) = wire.close(fetch.requestor) {
            self.notes.push(Note::Unclosed(error));
        }
        self.completions
            .push((fetch.representation_request.completer, outcome));
    }
}

/// The requests that make and end a fetch's requestor, sent with the
/// transfer's lock held: a fetch is made and ended on the wire in the order
/// its state changes, whatever thread changes it, so no window is made for a
/// fetch already ended. They are queued, not flushed; nothing waits for the
/// server under the lock.
struct Wire<'a> {
    connection: &'a X11Connection,
    selection: xproto::Atom,
    property: xproto::Atom,
}

impl Wire<'_> {
    /// Make `requestor` and ask the source to convert into it. The window
    /// hears its properties change, which an `INCR` answer comes by, and its
    /// own destruction, which ends what this transfer's own source writes to
    /// it: an X client's event mask on a window is one, so the source,
    /// writing to a requestor of its own client, leaves the mask as made.
    fn open(
        &self,
        requestor: xproto::Window,
        target: xproto::Atom,
        time: xproto::Timestamp,
    ) -> Result<(), ConnectionError> {
        let xcb = self.connection.xcb();
        xcb.create_window(
            0,
            requestor,
            self.connection.root(),
            -1,
            -1,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            COPY_FROM_PARENT,
            &CreateWindowAux::new()
                .event_mask(EventMask::PROPERTY_CHANGE | EventMask::STRUCTURE_NOTIFY),
        )
        .map(drop)
        .and_then(|()| {
            xcb.convert_selection(requestor, self.selection, target, self.property, time)
                .map(drop)
        })
    }

    /// Destroy `requestor`: what a source writes to it late goes nowhere.
    fn close(&self, requestor: xproto::Window) -> Result<(), ConnectionError> {
        self.connection.xcb().destroy_window(requestor).map(drop)
    }
}

impl State {
    /// Retire `id`: its fetches and waiting requests resolve as
    /// [`TransferError::SourceGone`], and what waits for another offer
    /// starts in the fetches it leaves.
    fn retire(&mut self, id: DataTransferId, wire: &Wire<'_>, after: &mut After) -> Option<Offer> {
        let _ = self.table.retire(id);
        self.end_requests(id, wire, after);
        let offer = self.offers.remove(&id)?;
        if let Some(source) = offer.source {
            self.release(source, after);
        }
        Some(offer)
    }

    /// Resolve the fetches and waiting requests of `id` as
    /// [`TransferError::SourceGone`], and start what waits for another
    /// offer in the fetches they leave.
    fn end_requests(&mut self, id: DataTransferId, wire: &Wire<'_>, after: &mut After) {
        let (stale, kept): (Vec<Fetch>, Vec<Fetch>) = std::mem::take(&mut self.fetches)
            .into_iter()
            .partition(|fetch| fetch.representation_request.id == id);
        self.fetches = kept;
        for fetch in stale {
            after.end(wire, fetch, Err(TransferError::SourceGone));
        }
        let (stale, kept): (
            VecDeque<RepresentationRequest>,
            VecDeque<RepresentationRequest>,
        ) = std::mem::take(&mut self.waiting)
            .into_iter()
            .partition(|representation_request| representation_request.id == id);
        self.waiting = kept;
        for representation_request in stale {
            after.gone(representation_request.completer);
        }
        self.start_waiting(wire, after);
    }

    /// The drag may no longer need to hear `source`: the loop's turn ends
    /// by asking ([`Self::released`]).
    fn release(&mut self, source: xproto::Window, after: &mut After) {
        self.released.push(source);
        after.wake = true;
    }

    /// Whether the hover or a live offer still names `source`.
    fn names_source(&self, source: xproto::Window) -> bool {
        self.hover
            .as_ref()
            .is_some_and(|hover| hover.source == source)
            || self
                .offers
                .values()
                .any(|offer| offer.source == Some(source))
    }

    /// The server destroyed `window`. A hover it was the source of ends as
    /// if it left; a dropped offer of it stays the window's to conclude, its
    /// requests answered [`TransferError::SourceGone`] now and from now on.
    /// Nothing more is selected on it: it is not there.
    fn source_destroyed(&mut self, window: xproto::Window, wire: &Wire<'_>, after: &mut After) {
        if self
            .hover
            .as_ref()
            .is_some_and(|hover| hover.source == window)
        {
            self.end_hover(wire, after);
        }
        let dropped: Vec<DataTransferId> = self
            .offers
            .iter_mut()
            .filter(|(_, offer)| offer.source == Some(window))
            .map(|(id, offer)| {
                offer.source = None;
                *id
            })
            .collect();
        for id in dropped {
            self.end_requests(id, wire, after);
        }
        self.released.retain(|&source| source != window);
    }

    /// The window that hears a drag over `over`: its own X window or that of a popup of it.
    fn shown_on(&self, over: xproto::Window) -> Option<xproto::Window> {
        let window = self.popups.get(&over).map_or(over, |window| window.xid);
        self.windows.contains_key(&window).then_some(window)
    }

    /// End the drag over a window: its offer, if minted and not dropped, is
    /// retired, and the window hears `Exited`.
    fn end_hover(&mut self, wire: &Wire<'_>, after: &mut After) {
        let Some(hover) = self.hover.take() else {
            return;
        };
        self.release(hover.source, after);
        let Phase::Over(id) = hover.phase else {
            return;
        };
        self.retire(id, wire, after);
        if let Some(target) = self.windows.get(&hover.window.xid) {
            after.dispatch = Some((target.clone(), DragDropEvent::Exited { id }));
        }
    }

    /// Start the waiting requests the fetches have room for, each with a
    /// requestor of its own.
    fn start_waiting(&mut self, wire: &Wire<'_>, after: &mut After) {
        while self.fetches.len() < MAX_TRANSFERS {
            let Some(representation_request) = self.waiting.pop_front() else {
                return;
            };
            if representation_request.completer.is_cancelled() {
                after.gone(representation_request.completer);
                continue;
            }
            // An id is the client's to number: no round trip but when its
            // range runs out.
            let requestor = match wire.connection.xcb().generate_id() {
                Ok(requestor) => requestor,
                Err(error) => {
                    after.notes.push(Note::NoId(error));
                    after.gone(representation_request.completer);
                    continue;
                }
            };
            if let Err(error) = wire.open(
                requestor,
                representation_request.target,
                representation_request.time,
            ) {
                // The fetch times out.
                after.notes.push(Note::Unopened(error));
            }
            after.wake = true;
            self.fetches.push(Fetch {
                requestor,
                representation_request,
                incremental: None,
                deadline: Instant::now() + TRANSFER_TIMEOUT,
            });
        }
    }

    /// The fetch converting into `requestor`.
    fn fetch(&mut self, requestor: xproto::Window) -> Option<&mut Fetch> {
        self.fetches
            .iter_mut()
            .find(|fetch| fetch.requestor == requestor)
    }

    /// Take the fetch converting into `requestor` out.
    fn take_fetch(&mut self, requestor: xproto::Window) -> Option<Fetch> {
        let at = self
            .fetches
            .iter()
            .position(|fetch| fetch.requestor == requestor)?;
        Some(self.fetches.swap_remove(at))
    }
}

/// The X11 host's drag and drop: its windows as XDND targets, and as the
/// sources of the sessions they start.
pub(crate) struct X11Drag {
    connection: Arc<X11Connection>,
    /// What the platform's features hear of peers' windows, shared with the
    /// windows and the loop: the drag's sources and `INCR` requestors.
    peers: Rc<PeerWindows>,
    atoms: Atoms,
    /// Wakes the owner's loop, which reads the deadline of a fetch a request
    /// started.
    wake: Box<dyn Fn() + Send + Sync>,
    state: RefCell<State>,
    /// The session a window started, on the thread that made the transfer.
    session: RefCell<Option<source::Session>>,
    /// What the session's steps found, emitted once the session is back in
    /// its cell.
    reports: RefCell<Vec<source::Report>>,
    /// The windows whose press a session took, for the loop to have their
    /// input end it.
    taken: RefCell<Vec<xproto::Window>>,
    /// The server time of the last pointer or key event the loop heard.
    last_time: Cell<u32>,
}

impl std::fmt::Debug for X11Drag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("X11Drag").finish_non_exhaustive()
    }
}

impl X11Drag {
    /// The transfer on the connection of `peers`, the table it hears peers'
    /// windows through, calling `wake` to have the owner's loop read its
    /// deadlines again.
    ///
    /// # Errors
    /// [`PlatformError::Init`](crate::PlatformError::Init) when its atoms
    /// cannot be interned.
    pub(crate) fn try_new(
        peers: &Rc<PeerWindows>,
        wake: Box<dyn Fn() + Send + Sync>,
    ) -> Result<Rc<Self>, crate::PlatformError> {
        let connection = peers.connection();
        Ok(Rc::new(Self {
            connection: Arc::clone(connection),
            peers: Rc::clone(peers),
            atoms: Atoms::intern(connection)?,
            wake,
            state: RefCell::new(State::default()),
            session: RefCell::new(None),
            reports: RefCell::new(Vec::new()),
            taken: RefCell::new(Vec::new()),
            last_time: Cell::new(0),
        }))
    }

    /// Send `data` of `kind` to `window`.
    fn send(&self, window: xproto::Window, kind: xproto::Atom, data: [u32; 5]) {
        let event = ClientMessageEvent::new(32, window, kind, data);
        if let Err(error) =
            self.connection
                .xcb()
                .send_event(false, window, EventMask::NO_EVENT, event)
        {
            tracing::debug!(%error, "cannot send an XDND message");
        }
    }

    /// The requests of the fetches' requestors.
    fn wire(&self) -> Wire<'_> {
        Wire {
            connection: &self.connection,
            selection: self.atoms.selection,
            property: self.atoms.property,
        }
    }

    /// Do what a step left, with no lock held, and flush what it sent; a
    /// panic of the window's handler resumes once the step's completions
    /// are made.
    fn finish(&self, after: After) {
        if let Err(failure) = self.try_finish(after) {
            failure.raise();
        }
    }

    /// [`Self::finish`], handing back the handler's panic, so a step that
    /// owes the source an answer sends it before the panic goes on.
    fn try_finish(&self, after: After) -> Result<(), CaughtPanic> {
        let flushed = self.connection.xcb().flush();
        if after.wake {
            (self.wake)();
        }
        let dispatched = catch(|| {
            if let Some((target, event)) = after.dispatch {
                target
                    .delivery
                    .dispatch_input(PlatformInput::DragDrop(event));
            }
        });
        // A request accepted before the handler failed is still answered,
        // each in its own containment: a waker that panics leaves the rest
        // answered, and the first failure goes on; a later one is discarded
        // under containment (ADR-0281 §2). The diagnostics go last, each
        // contained too: a subscriber is user code.
        let mut failure = FirstPanic::new();
        if let Err(dispatch) = dispatched {
            failure.absorb(FirstPanic::from(dispatch));
        }
        let mut contain = |step: &mut dyn FnMut()| {
            let _: Option<()> = failure.contain(step);
        };
        for (completer, result) in after.completions {
            let mut answer = Some((completer, result));
            contain(&mut || {
                if let Some((completer, result)) = answer.take() {
                    completer.complete(result);
                }
            });
        }
        for note in &after.notes {
            contain(&mut || note.emit());
        }
        if let Err(error) = flushed {
            contain(&mut || tracing::debug!(%error, "cannot send the XDND transfer's requests"));
        }
        failure.into_caught().map_or(Ok(()), Err)
    }

    /// What the server names `atoms` that the transfer has not asked about
    /// yet, asked in one batch, each atom once.
    fn learn_names(&self, atoms: &[xproto::Atom]) {
        let mut unknown: Vec<xproto::Atom> = {
            let state = self.state.borrow();
            atoms
                .iter()
                .copied()
                .filter(|atom| !state.names.contains_key(atom))
                .collect()
        };
        unknown.sort_unstable();
        unknown.dedup();
        if unknown.is_empty() {
            return;
        }
        let xcb = self.connection.xcb();
        let cookies: Vec<_> = unknown
            .iter()
            .map(|&atom| xcb.get_atom_name(atom).ok())
            .collect();
        // A refusal is kept as `None` too: the server sends a name whole
        // before its length is known, so one is asked for once.
        let named: Vec<(xproto::Atom, Option<String>)> = unknown
            .into_iter()
            .zip(cookies)
            .map(|(atom, cookie)| {
                let name = cookie
                    .and_then(|cookie| cookie.reply().ok())
                    .filter(|reply| reply.name.len() <= MAX_NAME_LEN)
                    .and_then(|reply| String::from_utf8(reply.name).ok());
                (atom, name)
            })
            .collect();
        let mut state = self.state.borrow_mut();
        if state.names.len().saturating_add(named.len()) > MAX_NAMES {
            // Names are learned again as sources offer them.
            state.names.clear();
        }
        state.names.extend(named);
    }

    /// The atoms of a source's property `name`, at most `most`.
    fn atoms_of(&self, source: xproto::Window, name: xproto::Atom, most: u32) -> Vec<xproto::Atom> {
        self.connection
            .xcb()
            .get_property(false, source, name, AtomEnum::ATOM, 0, most)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .and_then(|reply| reply.value32().map(Iterator::collect))
            .unwrap_or_default()
    }

    /// The position `root` on the root window, in `target`'s logical
    /// pixels; `None` when the server cannot place it.
    fn position_in(&self, target: &InputTarget, root: (i16, i16)) -> Option<Point<f64>> {
        let reply = self
            .connection
            .xcb()
            .translate_coordinates(self.connection.root(), target.window.xid, root.0, root.1)
            .ok()?
            .reply()
            .ok()?;
        let scale = target.scale.get();
        Some(Point::new(
            scale.to_logical(f64::from(reply.dst_x)),
            scale.to_logical(f64::from(reply.dst_y)),
        ))
    }

    /// A drag entered `over`, `window`'s own or a popup of it; one that never left is left first.
    fn enter(
        &self,
        (window, over): (xproto::Window, xproto::Window),
        source: xproto::Window,
        version: u32,
        listed: bool,
        types: Vec<xproto::Atom>,
    ) {
        let mut after = After::default();
        let entered = {
            let mut state = self.state.borrow_mut();
            state.end_hover(&self.wire(), &mut after);
            match state.windows.get(&window) {
                Some(target) if version >= model::OLDEST => {
                    let target = target.window;
                    state.hover = Some(Hover {
                        source,
                        window: target,
                        over,
                        version,
                        types: Arc::from([]),
                        phase: Phase::Entered,
                        listed: None,
                    });
                    true
                }
                Some(_) => {
                    after.notes.push(Note::OldSource(version));
                    false
                }
                None => false,
            }
        };
        // The new hover learns its types before a failure of the hover it
        // replaced goes on: the next position must not offer a drag with
        // none. A failure of a step after it is folded behind the first.
        let mut failure = FirstPanic::new();
        if let Err(caught) = self.try_finish(after) {
            failure.absorb(FirstPanic::from(caught));
        }
        if entered {
            match self.watch_source(source) {
                SourceWatch::Watched => self.learn_types(source, listed, types),
                SourceWatch::Destroyed => {
                    if let Err(caught) = self.end_source(source) {
                        failure.absorb(FirstPanic::from(caught));
                    }
                }
                SourceWatch::Abandoned => {
                    let mut after = After::default();
                    {
                        let mut state = self.state.borrow_mut();
                        if state
                            .hover
                            .as_ref()
                            .is_some_and(|hover| hover.source == source)
                        {
                            state.end_hover(&self.wire(), &mut after);
                        }
                    }
                    if let Err(caught) = self.try_finish(after) {
                        failure.absorb(FirstPanic::from(caught));
                    }
                }
            }
        }
        failure.resume();
    }

    /// Hear the end of `source`'s window, which entered a window: a source
    /// that crashes is known only by its window going. The selection is
    /// checked: a window already gone sent its `DestroyNotify` to nobody that
    /// asked, and only the refusal tells ([`SourceWatch::Destroyed`]). A live
    /// source owns `XdndSelection` for as long as it drags, and a dead one's
    /// ownership reverts to nobody, so a selection nobody owns after the
    /// window is heard is a source that went, even when another client's
    /// new window took its id meanwhile ([`SourceWatch::Abandoned`]).
    ///
    /// The platform's own windows are not selected on here: each of them
    /// hears its own end as it is made.
    fn watch_source(&self, source: xproto::Window) -> SourceWatch {
        match self.peers.hear_peer(
            source,
            PeerInterest::DropSource,
            EventMask::STRUCTURE_NOTIFY,
        ) {
            PeerHeard::Heard => {}
            PeerHeard::Gone => return SourceWatch::Destroyed,
            PeerHeard::Failed(error) => {
                tracing::debug!(%error, "cannot hear the end of an XDND source");
                return SourceWatch::Watched;
            }
            // The platform's own window, which hears its own end.
            PeerHeard::NotAPeer => return SourceWatch::Watched,
        }
        let owner = self
            .connection
            .xcb()
            .get_selection_owner(self.atoms.selection)
            .map_err(ReplyError::from)
            .and_then(x11rb::cookie::Cookie::reply);
        match owner {
            Ok(reply) if reply.owner == NONE => SourceWatch::Abandoned,
            Ok(_) => SourceWatch::Watched,
            Err(error) => {
                tracing::debug!(%error, "cannot read the owner of XdndSelection");
                SourceWatch::Watched
            }
        }
    }

    /// The server destroyed `window`: the session lets go of what it wrote
    /// to it, and the hover and offers of which it is the source end
    /// ([`State::source_destroyed`]). A window neither names costs no lock
    /// past the look and sends nothing. The window's handler's panic is
    /// handed back.
    fn end_source(&self, window: xproto::Window) -> Result<(), CaughtPanic> {
        self.requestor_gone(window);
        let mut after = After::default();
        {
            let mut state = self.state.borrow_mut();
            if !state.names_source(window) {
                return Ok(());
            }
            state.source_destroyed(window, &self.wire(), &mut after);
        }
        self.try_finish(after)
    }

    /// Stop hearing each source whose hover ended or whose offer retired,
    /// that neither the hover nor a live offer names any more. Called only
    /// from the loop's turn, on the owner thread, where the table of peer
    /// windows is; a source a step off it released waits in
    /// [`State::released`] until then.
    fn release_sources(&self) {
        let released: Vec<xproto::Window> = {
            let mut state = self.state.borrow_mut();
            if state.released.is_empty() {
                return;
            }
            let mut released = std::mem::take(&mut state.released);
            released.sort_unstable();
            released.dedup();
            released.retain(|&source| !state.names_source(source));
            released
        };
        for source in released {
            if let PeerSelect::Sent(Err(error)) =
                self.peers.forget_peer(source, PeerInterest::DropSource)
            {
                tracing::debug!(%error, "cannot stop hearing an XDND source");
            }
        }
    }

    /// The hover `source` entered offers the types it lists, or `types`: of
    /// its `XdndTypeList`, the first [`MAX_OFFERED_TYPES`], as every host's
    /// drag reads its source's.
    fn learn_types(&self, source: xproto::Window, listed: bool, types: Vec<xproto::Atom>) {
        let types = if listed {
            let most = u32::try_from(MAX_OFFERED_TYPES).unwrap_or(u32::MAX);
            self.atoms_of(source, self.atoms.type_list, most)
        } else {
            types
        };
        self.learn_names(&types);
        let mut state = self.state.borrow_mut();
        let named: Vec<(xproto::Atom, &str)> = types
            .iter()
            .filter_map(|atom| Some((*atom, state.names.get(atom)?.as_deref()?)))
            .collect();
        let offered: Arc<[(xproto::Atom, Kind)]> = representations(&named).into();
        if let Some(hover) = state.hover.as_mut().filter(|hover| hover.source == source) {
            hover.types = offered;
        }
    }

    /// The pointer moved over `over`: the window it is of hears it, then the
    /// source is answered from the feedback cached after.
    fn position(
        &self,
        over: xproto::Window,
        source: xproto::Window,
        root: (i16, i16),
        time: xproto::Timestamp,
        action: xproto::Atom,
    ) {
        let ask = self.atoms.actions.is_ask(action);
        let entered = {
            let state = self.state.borrow();
            let hover =
                (state.hover.as_ref()).filter(|hover| hover.source == source && hover.over == over);
            hover.and_then(|hover| {
                let target = state.windows.get(&hover.window.xid)?;
                Some((target.clone(), ask && hover.listed.is_none()))
            })
        };
        let Some((target, read_list)) = entered else {
            // A position from a source that did not enter: refused.
            self.refuse(source, over);
            return;
        };
        let listed = read_list.then(|| {
            self.atoms_of(source, self.atoms.action_list, MAX_ACTIONS)
                .into_iter()
                .fold(TransferActions::empty(), |actions, atom| {
                    actions | self.atoms.actions.actions_of(atom)
                })
        });
        let position = self.position_in(&target, root);
        let mut after = After::default();
        let hovered = {
            let mut state = self.state.borrow_mut();
            let State {
                table,
                hover,
                offers,
                ..
            } = &mut *state;
            match hover.as_mut().filter(|hover| hover.source == source) {
                Some(hover) => {
                    if let Some(listed) = listed {
                        hover.listed = Some(listed);
                    }
                    let asked = if ask {
                        hover.listed.unwrap_or_default()
                    } else {
                        self.atoms.actions.actions_of(action)
                    };
                    let allowed = model::permitted(asked, hover.version);
                    match hover.phase {
                        Phase::Entered => {
                            let representations: Arc<[RepresentationDescriptor]> = hover
                                .types
                                .iter()
                                .map(|(_, kind)| RepresentationDescriptor {
                                    format: kind.format(),
                                    declared_len: None,
                                })
                                .collect();
                            let id = table.mint(Arc::clone(&representations));
                            offers.insert(
                                id,
                                Offer {
                                    source: Some(source),
                                    window: over,
                                    types: Arc::clone(&hover.types),
                                    feedback: DropFeedback::default(),
                                    allowed,
                                    position,
                                    time,
                                    dropped: None,
                                },
                            );
                            hover.phase = Phase::Over(id);
                            after.dispatch = Some((
                                target,
                                DragDropEvent::Entered {
                                    offer: DataTransferOffer::new(id, representations),
                                    allowed,
                                    position,
                                },
                            ));
                            Some(id)
                        }
                        Phase::Over(id) => {
                            if let Some(offer) = offers.get_mut(&id) {
                                offer.allowed = allowed;
                                offer.time = time;
                                // A point the window cannot place is no
                                // movement: it keeps the position it was
                                // told last.
                                if let Some(position) = position {
                                    offer.position = Some(position);
                                    after.dispatch = Some((
                                        target,
                                        DragDropEvent::Moved {
                                            id,
                                            allowed,
                                            position,
                                        },
                                    ));
                                }
                            }
                            Some(id)
                        }
                        Phase::Concluded => None,
                    }
                }
                None => None,
            }
        };
        let dispatched = self.try_finish(after);
        // The window may have concluded the offer, or closed, from inside its
        // callback: the answer is what is cached now. A handler that panicked
        // gave none, and the source still waits for one: it hears a refusal
        // before the panic goes on.
        let answer = hovered.filter(|_| dispatched.is_ok()).and_then(|id| {
            let state = self.state.borrow();
            let hovering = state
                .hover
                .as_ref()
                .is_some_and(|hover| hover.phase == Phase::Over(id));
            let offer = state.offers.get(&id).filter(|_| hovering)?;
            offer.feedback.resolve(offer.allowed)
        });
        let action = answer.map(|action| self.atoms.actions.atom_of(action));
        self.send(source, self.atoms.status, model::status(over, action));
        self.flush();
        if let Err(failure) = dispatched {
            failure.raise();
        }
    }

    /// Marks `xid` as an XDND target.
    fn mark_aware(&self, xid: xproto::Window) {
        if let Err(error) = self.connection.xcb().change_property32(
            PropMode::REPLACE,
            xid,
            self.atoms.aware,
            AtomEnum::ATOM,
            &[model::VERSION],
        ) {
            tracing::debug!(%error, "cannot mark an X11 window as an XDND target");
        }
    }

    /// Refuse a drag over `window`.
    fn refuse(&self, source: xproto::Window, window: xproto::Window) {
        self.send(source, self.atoms.status, model::status(window, None));
        self.flush();
    }

    /// Answer a source that names `over`, a window or a popup that closed under its drag: it asks
    /// again only as the pointer moves, and a drop there would wait for its finish.
    fn answer_for_gone(&self, message: &Message, over: xproto::Window) {
        match *message {
            Message::Position { source, .. } => self.refuse(source, over),
            Message::Drop { source, .. } => {
                self.send(source, self.atoms.finished, model::finished(over, None));
                self.flush();
            }
            Message::Enter { .. } | Message::Leave { .. } => {}
        }
    }

    /// Whether a fetch converts into `window`.
    fn fetching(&self, window: xproto::Window) -> bool {
        self.state
            .borrow()
            .fetches
            .iter()
            .any(|fetch| fetch.requestor == window)
    }

    fn flush(&self) {
        if let Err(error) = self.connection.xcb().flush() {
            tracing::debug!(%error, "cannot send an XDND message");
        }
    }

    /// The drag left, or its source gave up.
    fn leave(&self, over: xproto::Window, source: xproto::Window) {
        let mut after = After::default();
        {
            let mut state = self.state.borrow_mut();
            if state
                .hover
                .as_ref()
                .is_some_and(|hover| hover.source == source && hover.over == over)
            {
                state.end_hover(&self.wire(), &mut after);
            }
        }
        self.finish(after);
    }

    /// The user dropped: the window hears `Dropped` with the action its
    /// cached feedback resolves, or `Exited` when it refuses, which the
    /// source hears at once.
    fn drop_on(&self, over: xproto::Window, source: xproto::Window, time: xproto::Timestamp) {
        let mut after = After::default();
        let (refused, dropped) = {
            let mut state = self.state.borrow_mut();
            let hover =
                (state.hover.as_ref()).filter(|hover| hover.source == source && hover.over == over);
            let Some(hover) = hover else {
                drop(state);
                // No drag of it is here: it would wait for the finish.
                self.send(source, self.atoms.finished, model::finished(over, None));
                self.flush();
                return;
            };
            let window = hover.window.xid;
            let accepted = match hover.phase {
                Phase::Over(id) => state
                    .offers
                    .get(&id)
                    .and_then(|offer| offer.feedback.resolve(offer.allowed))
                    .zip(state.windows.get(&window).cloned())
                    .map(|(action, target)| (id, action, target)),
                Phase::Entered | Phase::Concluded => None,
            };
            if let Some((id, action, target)) = accepted {
                state.hover = None;
                let offer = state
                    .offers
                    .get_mut(&id)
                    .expect("BUG: a hovering offer is live");
                offer.dropped = Some(action);
                // A source that names no time leaves the last position's.
                if time != CURRENT_TIME {
                    offer.time = time;
                }
                after.dispatch = Some((
                    target,
                    DragDropEvent::Dropped {
                        id,
                        action,
                        position: offer.position,
                    },
                ));
                (None, Some(id))
            } else {
                state.end_hover(&self.wire(), &mut after);
                (Some(over), None)
            }
        };
        if let Some(window) = refused {
            self.send(source, self.atoms.finished, model::finished(window, None));
        }
        let dispatched = self.try_finish(after);
        if let (Err(_), Some(id)) = (&dispatched, dropped) {
            // A handler that panicked as it heard the drop will not conclude
            // it: the source, which waits for the finish, hears it refused.
            self.abandon_drop(id);
        }
        if let Err(failure) = dispatched {
            failure.raise();
        }
    }

    /// Retire the dropped offer `id` the window will not conclude, and
    /// finish it unaccepted; an offer the window concluded already is gone.
    /// A failure on the way is discarded: the window's goes on.
    fn abandon_drop(&self, id: DataTransferId) {
        let mut after = After::default();
        let finished = {
            let mut state = self.state.borrow_mut();
            if state
                .offers
                .get(&id)
                .is_some_and(|offer| offer.dropped.is_some())
            {
                state
                    .retire(id, &self.wire(), &mut after)
                    .and_then(|offer| Some((offer.source?, offer.window)))
            } else {
                None
            }
        };
        if let Some((source, window)) = finished {
            self.send(source, self.atoms.finished, model::finished(window, None));
        }
        if let Err(failure) = self.try_finish(after) {
            drop(failure);
        }
    }

    /// The fetch converting into `requestor` read `property`, or failed.
    fn fetched(&self, requestor: xproto::Window, property: Result<PropertyRead, TransferError>) {
        let mut after = After::default();
        {
            let mut state = self.state.borrow_mut();
            let Some(fetch) = state.fetch(requestor) else {
                return;
            };
            let limit = fetch.representation_request.limit;
            let outcome = match property {
                Err(error) => Some(Err(error)),
                Ok(PropertyRead::Incremental(announced)) => {
                    if let Some(error) = too_large(announced, limit) {
                        Some(Err(error))
                    } else {
                        // What a source announces is reserved only up to a
                        // bound: the chunks prove the rest.
                        fetch.incremental = Some(Vec::with_capacity(announced.min(RESERVED)));
                        fetch.deadline = Instant::now() + TRANSFER_TIMEOUT;
                        None
                    }
                }
                Ok(PropertyRead::Chunk(chunk)) => {
                    let bytes = fetch
                        .incremental
                        .as_mut()
                        .expect("BUG: a chunk is read only of an INCR fetch");
                    if let Some(error) = too_large(bytes.len().saturating_add(chunk.len()), limit) {
                        Some(Err(error))
                    } else {
                        bytes.extend_from_slice(&chunk);
                        fetch.deadline = Instant::now() + TRANSFER_TIMEOUT;
                        None
                    }
                }
                Ok(PropertyRead::Done(bytes)) => {
                    let bytes = fetch.incremental.take().unwrap_or(bytes);
                    // Measured before it is made, which can take more than
                    // the bytes read.
                    let len = fetch.representation_request.kind.decoded_len(&bytes);
                    Some(
                        too_large(len, limit).map_or_else(
                            || Ok(fetch.representation_request.kind.payload(bytes)),
                            Err,
                        ),
                    )
                }
            };
            if let Some(outcome) = outcome {
                let fetch = state
                    .take_fetch(requestor)
                    .expect("BUG: the fetch was found under this lock");
                after.end(&self.wire(), fetch, outcome);
                state.start_waiting(&self.wire(), &mut after);
            }
        }
        self.finish(after);
    }

    /// The source answered a conversion.
    fn selection_notify(&self, event: &SelectionNotifyEvent) {
        let limit = {
            let mut state = self.state.borrow_mut();
            let Some(fetch) = state.fetch(event.requestor) else {
                return;
            };
            if fetch.incremental.is_some() || fetch.representation_request.target != event.target {
                return;
            }
            fetch.representation_request.limit
        };
        let property = if event.property == NONE {
            // The source refuses a type it offered.
            Err(TransferError::SourceGone)
        } else {
            self.read_property(event.requestor, None, limit)
        };
        self.fetched(event.requestor, property);
    }

    /// The source wrote an `INCR` chunk.
    fn property_notify(&self, event: &PropertyNotifyEvent) {
        if event.state != Property::NEW_VALUE || event.atom != self.atoms.property {
            return;
        }
        let found = {
            let mut state = self.state.borrow_mut();
            state.fetch(event.window).and_then(|fetch| {
                let held = fetch.incremental.as_ref()?.len();
                Some((held, fetch.representation_request.limit))
            })
        };
        let Some((held, limit)) = found else {
            return;
        };
        let property = self.read_property(event.window, Some(held), limit);
        self.fetched(event.window, property);
    }

    /// Read and delete the property of `requestor`, refusing it when it
    /// would take the fetch past `limit` bytes before it is read: the first
    /// answer of a conversion, or an `INCR` chunk after the `held` bytes.
    fn read_property(
        &self,
        requestor: xproto::Window,
        held: Option<usize>,
        limit: u64,
    ) -> Result<PropertyRead, TransferError> {
        let first = held.is_none();
        let held = held.unwrap_or_default();
        let xcb = self.connection.xcb();
        let property = self.atoms.property;
        let failed = |error: &dyn std::fmt::Display| {
            tracing::debug!(%error, "cannot read the XDND source's data");
            TransferError::SourceGone
        };
        // One read, deleting what it takes: at most a byte past what the
        // fetch has left, so a value past the limit says so in
        // `bytes_after` and is measured without being held. The server
        // sends only what the property holds.
        let room = limit.saturating_sub(u64::try_from(held).unwrap_or(u64::MAX));
        let words = u32::try_from(room / 4 + 1).unwrap_or(u32::MAX);
        let reply = xcb
            .get_property(true, requestor, property, AtomEnum::ANY, 0, words)
            .map_err(|error| failed(&error))?
            .reply()
            .map_err(|error| failed(&error))?;
        if first && reply.type_ == self.atoms.incr {
            // The announcement is its first word, whatever else the source
            // wrote; deleting it asked for the first chunk.
            if reply.bytes_after != 0 {
                drop(xcb.delete_property(requestor, property));
            }
            let announced = reply
                .value32()
                .and_then(|mut words| words.next())
                .ok_or(TransferError::SourceGone)?;
            return Ok(PropertyRead::Incremental(
                usize::try_from(announced).unwrap_or(usize::MAX),
            ));
        }
        let len = usize::try_from(reply.bytes_after)
            .unwrap_or(usize::MAX)
            .saturating_add(reply.value.len())
            .saturating_add(held);
        if reply.bytes_after != 0 || too_large(len, limit).is_some() {
            // The server deletes a property only once it is read whole.
            drop(xcb.delete_property(requestor, property));
            return Err(too_large(len, limit).unwrap_or(TransferError::SourceGone));
        }
        let bytes = reply.value;
        Ok(if first || bytes.is_empty() {
            PropertyRead::Done(bytes)
        } else {
            PropertyRead::Chunk(bytes)
        })
    }
}

impl LoopDrag for X11Drag {
    fn drag_source(self: Rc<Self>, window: WindowRef) -> Rc<dyn PlatformDragSource> {
        Rc::new(X11DragSource::new(self, window))
    }

    fn window_opened(&self, target: InputTarget) {
        let xid = target.window.xid;
        self.mark_aware(xid);
        let replaced = self.state.borrow_mut().windows.insert(xid, target);
        // The entry a window with the same X id left goes with no lock held.
        drop(replaced);
    }

    fn popup_opened(&self, popup: xproto::Window, window: WindowRef) {
        self.mark_aware(popup);
        self.state.borrow_mut().popups.insert(popup, window);
    }

    fn popup_closed(&self, popup: xproto::Window) {
        let mut after = After::default();
        {
            let mut state = self.state.borrow_mut();
            state.popups.remove(&popup);
            // The source enters what is under the pointer as it moves, and is refused until then.
            if state
                .hover
                .as_ref()
                .is_some_and(|hover| hover.over == popup)
            {
                state.end_hover(&self.wire(), &mut after);
            }
        }
        self.finish(after);
    }

    fn window_closed(&self, window: WindowRef) {
        self.session_window_closed(window.xid);
        let mut after = After::default();
        let removed = {
            let mut state = self.state.borrow_mut();
            if state
                .windows
                .get(&window.xid)
                .is_none_or(|target| target.window.id != window.id)
            {
                return;
            }
            let removed = state.windows.remove(&window.xid);
            state.popups.retain(|_, of| of.id != window.id);
            // The drag over it ends with nothing to tell; a drop the window
            // took stays until its target concludes it.
            if state
                .hover
                .as_ref()
                .is_some_and(|hover| hover.window.id == window.id)
            {
                state.end_hover(&self.wire(), &mut after);
            }
            removed
        };
        drop(removed);
        self.finish(after);
    }

    fn event(&self, event: &Event) -> bool {
        if self.session_event(event) {
            return true;
        }
        match event {
            Event::ClientMessage(message) if message.format == 32 => {
                let Some(read) = Message::read(
                    message.type_,
                    message.data.as_data32(),
                    &self.atoms.messages,
                ) else {
                    return false;
                };
                let over = message.window;
                let shown = self.state.borrow().shown_on(over);
                let Some(window) = shown else {
                    self.answer_for_gone(&read, over);
                    return true;
                };
                match read {
                    Message::Enter {
                        source,
                        version,
                        listed,
                        types,
                    } => self.enter((window, over), source, version, listed, types),
                    Message::Position {
                        source,
                        root,
                        time,
                        action,
                    } => self.position(over, source, root, time, action),
                    Message::Leave { source } => self.leave(over, source),
                    Message::Drop { source, time } => self.drop_on(over, source, time),
                }
                true
            }
            Event::SelectionNotify(notify) if self.fetching(notify.requestor) => {
                self.selection_notify(notify);
                true
            }
            Event::PropertyNotify(property) if self.fetching(property.window) => {
                self.property_notify(property);
                true
            }
            _ => false,
        }
    }

    fn window_destroyed(&self, window: xproto::Window) {
        if let Err(failure) = self.end_source(window) {
            failure.raise();
        }
    }

    fn deadline(&self) -> Option<Instant> {
        let fetches = self
            .state
            .borrow()
            .fetches
            .iter()
            .map(|fetch| fetch.deadline)
            .min();
        fetches.into_iter().chain(self.session_deadline()).min()
    }

    fn pointers_taken(&self) -> Vec<xproto::Window> {
        self.taken_pointers()
    }

    fn expire(&self, now: Instant) {
        self.session_expire(now);
        self.release_sources();
        let mut after = After::default();
        {
            let mut state = self.state.borrow_mut();
            let (ended, live): (Vec<Fetch>, Vec<Fetch>) = std::mem::take(&mut state.fetches)
                .into_iter()
                .partition(|fetch| {
                    fetch.deadline <= now || fetch.representation_request.completer.is_cancelled()
                });
            state.fetches = live;
            if !ended.is_empty() {
                for fetch in ended {
                    let error = if fetch.deadline <= now {
                        TransferError::TimedOut
                    } else {
                        TransferError::SourceGone
                    };
                    after.end(&self.wire(), fetch, Err(error));
                }
                state.start_waiting(&self.wire(), &mut after);
            }
        }
        self.finish(after);
    }
}
impl DragTransport for X11Drag {
    fn request(
        &self,
        id: DataTransferId,
        representation: RepresentationIndex,
        limits: TransferLimits,
    ) -> TransferRequest {
        let mut after = After::default();
        let request = {
            let mut state = self.state.borrow_mut();
            let Some(offer) = state.offers.get(&id) else {
                return TransferRequest::ready(Err(TransferError::StaleOffer(id)));
            };
            let Some((target, kind)) = offer.types.get(usize::from(representation.0)).cloned()
            else {
                return TransferRequest::ready(Err(TransferError::UnknownRepresentation {
                    id,
                    index: representation,
                }));
            };
            if offer.source.is_none() {
                return TransferRequest::ready(Err(TransferError::SourceGone));
            }
            let time = offer.time;
            // Prune cancelled waiters before enforcing `MAX_WAITING_TRANSFERS`, dropping
            // cancelled completers after the borrow ends (ADR-0287).
            let mut pruned_completers = Vec::new();
            let mut kept = std::collections::VecDeque::with_capacity(state.waiting.len());
            while let Some(representation_request) = state.waiting.pop_front() {
                if representation_request.completer.is_cancelled() {
                    pruned_completers.push(representation_request.completer);
                } else {
                    kept.push_back(representation_request);
                }
            }
            state.waiting = kept;
            let request = if state.waiting.len() >= MAX_WAITING_TRANSFERS {
                TransferRequest::ready(Err(TransferError::Busy))
            } else {
                let (request, completer) = TransferRequest::pending();
                state.waiting.push_back(RepresentationRequest {
                    id,
                    target,
                    kind,
                    time,
                    limit: limits.max_bytes,
                    completer,
                });
                state.start_waiting(&self.wire(), &mut after);
                request
            };
            drop(state);
            drop(pruned_completers);
            request
        };
        self.finish(after);
        request
    }

    fn update_drop_feedback(&self, id: DataTransferId, feedback: DropFeedback) {
        if let Some(offer) = self
            .state
            .borrow_mut()
            .offers
            .get_mut(&id)
            .filter(|offer| offer.dropped.is_none())
        {
            offer.feedback = feedback;
        }
    }

    fn conclude_drop(&self, id: DataTransferId, conclusion: DropConclusion) {
        let mut after = After::default();
        let finished = {
            let mut state = self.state.borrow_mut();
            if let Some(hover) = state
                .hover
                .as_mut()
                .filter(|hover| hover.phase == Phase::Over(id))
            {
                hover.phase = Phase::Concluded;
            }
            state
                .retire(id, &self.wire(), &mut after)
                .and_then(|offer| {
                    let action = offer.dropped?;
                    Some((offer.source?, offer.window, action))
                })
        };
        if let Some((source, window, action)) = finished {
            let taken = conclusion == DropConclusion::Taken;
            let action = taken.then(|| self.atoms.actions.atom_of(action));
            self.send(source, self.atoms.finished, model::finished(window, action));
        }
        self.finish(after);
    }
}
