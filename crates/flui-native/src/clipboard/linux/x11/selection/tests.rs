//! The thread's state driven by the case on its own thread, over the run's X
//! server.

use flui_foundation::testing::capability::Capability;
use flui_foundation::testing::eventually;
use std::sync::Arc;

use flui_foundation::panic::FirstPanic;
use flui_platform::transfer::{TransferLimits, TransferPayload};
use flui_platform::{
    ClipboardAsk, ClipboardError, ClipboardExpiry, ClipboardFormat, ClipboardPayloadRead,
    ClipboardWrite,
};
use web_time::Instant;
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{self, ConnectionExt as _, Property};
use x11rb::protocol::{ErrorKind, Event};
use x11rb::rust_connection::RustConnection;
use x11rb::x11_utils::X11Error;

use super::super::command::{Command, Generation, Name, Notice, PendingReply, Reader};
use super::super::connection::{ReplyOutcome, connect, reply_within};
use super::super::tests::PrivateServer;
use super::answer::{Ask, not_before};
use super::marks::SENT_EVENT;
use super::own::{Content, Encodings, SelectionOwnership};
use super::read::append;
use super::report::Diagnostic;
use super::representation::{Body, Representation};
use super::request::{Conversion, Request, Verdict};
use super::transfer::NotHeard;
use super::{MAX_EVENTS_PER_STEP, Selections};
use crate::clipboard::text::TextForm;
use crate::host::{ExpiredClear, ExpiredEntry, MAX_TEXT, TRANSFER_TIMEOUT};
use crate::testing::clipboard::SettlingOwner;

/// The clipboard thread's state on the run's X server, driven by the case
/// on its own thread; `None` without an X server.
fn selections() -> Option<Selections> {
    let present = std::env::var_os("DISPLAY").is_some_and(|display| !display.is_empty());
    let () = Capability::X11.offered(present.then_some(()))?;
    Some(selections_on(None))
}

/// The clipboard thread's state on the X server `display` names.
fn selections_on(display: Option<&str>) -> Selections {
    let (connection, screen) = connect(display).expect("the X server answers");
    let notice = Arc::new(Notice::new(Box::new(|| {})));
    Selections::try_new(connection, screen, notice).expect("the window is made")
}

/// Write text to the clipboard and handle events, as the thread's steps
/// do, until the write owns it or fails to.
fn write_clipboard(selections: &mut Selections) {
    selections
        .claim(
            Name::Clipboard,
            Content::Text(Encodings::new(ClipboardWrite::text("owned"))),
        )
        .expect("the connection holds");
    selections.connection.flush().expect("the connection holds");
    eventually(
        "the write's time comes",
        std::time::Duration::from_secs(10),
        || {
            if selections.clipboard.pending.is_none() {
                return Some(());
            }
            selections
                .handle_events(MAX_EVENTS_PER_STEP)
                .expect("the connection holds");
            None
        },
    );
}

/// A requestor's window on a connection of its own.
fn requestor() -> (RustConnection, xproto::Window) {
    requestor_on(None)
}

/// A requestor's window on a connection of its own to the X server
/// `display` names.
fn requestor_on(display: Option<&str>) -> (RustConnection, xproto::Window) {
    let (connection, screen) = RustConnection::connect(display).expect("the X server answers");
    let root = connection.setup().roots[screen].root;
    let window = connection.generate_id().expect("an id");
    connection
        .create_window(
            x11rb::COPY_DEPTH_FROM_PARENT,
            window,
            root,
            0,
            0,
            1,
            1,
            0,
            xproto::WindowClass::INPUT_ONLY,
            x11rb::COPY_FROM_PARENT,
            &xproto::CreateWindowAux::new(),
        )
        .expect("the request is sent");
    connection
        .get_input_focus()
        .expect("the request is sent")
        .reply()
        .expect("the server answers");
    (connection, window)
}

/// A request of the primary selection from `requestor` into property 1.
fn request(requestor: xproto::Window) -> xproto::SelectionRequestEvent {
    xproto::SelectionRequestEvent {
        response_type: xproto::SELECTION_REQUEST_EVENT,
        sequence: 0,
        time: x11rb::CURRENT_TIME,
        owner: x11rb::NONE,
        requestor,
        selection: xproto::Atom::from(xproto::AtomEnum::PRIMARY),
        target: xproto::Atom::from(xproto::AtomEnum::STRING),
        property: 1,
    }
}

/// [`request`]'s target, answered with `verdict`.
fn converting(verdict: Verdict) -> Conversion {
    Conversion {
        target: xproto::Atom::from(xproto::AtomEnum::STRING),
        property: 1,
        verdict,
    }
}

/// The property of the next `SelectionNotify` `connection` hears.
fn told(connection: &RustConnection) -> xproto::Atom {
    eventually(
        "the requestor is told",
        std::time::Duration::from_secs(10),
        || {
            if let Some(Event::SelectionNotify(notify)) =
                connection.poll_for_event().expect("the connection holds")
            {
                return Some(notify.property);
            }
            None
        },
    )
}

/// A `tracing` subscriber that panics at every event, as an application's
/// faulty one does.
struct PanicsAtEvents;

impl tracing::Subscriber for PanicsAtEvents {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}

    fn event(&self, _: &tracing::Event<'_>) {
        panic!("a subscriber's own failure");
    }

    fn enter(&self, _: &tracing::span::Id) {}

    fn exit(&self, _: &tracing::span::Id) {}
}

/// A request the owner thread left past its deadline is refused though
/// the subscriber that hears of it panics: the refusal is queued before
/// the report is made.
#[test]
fn a_failing_subscriber_loses_no_refusal_of_an_expired_request() {
    let Some(mut selections) = selections() else {
        return;
    };
    let now = Instant::now();
    selections.asks.push(Ask {
        request: Request {
            event: request(0x0100_0001),
            conversions: vec![converting(Verdict::Asked(TextForm::Latin1))],
        },
        offer: Generation::default().next(),
        deadline: now,
    });
    let mut failure = FirstPanic::new();
    tracing::subscriber::with_default(PanicsAtEvents, || {
        failure.contain(|| selections.expire(now + TRANSFER_TIMEOUT));
        failure.contain(|| selections.report());
    });
    assert_eq!(
        selections.pending.unmarked.len(),
        1,
        "the refusal is queued for the next mark"
    );
}

/// A subscriber that panics at the thread's reports costs the clipboard
/// nothing: the panic does not leave the step, so the thread goes on
/// serving, and every report is made.
#[test]
fn a_failing_subscriber_does_not_end_the_clipboard() {
    let Some(mut selections) = selections() else {
        return;
    };
    selections
        .diagnostics
        .extend([Diagnostic::ServerLate, Diagnostic::ReadTimedOut]);
    let mut failure = FirstPanic::new();
    tracing::subscriber::with_default(PanicsAtEvents, || {
        failure.contain(|| selections.report());
    });
    assert!(failure.held().is_none(), "the step goes on");
    assert!(selections.diagnostics.is_empty(), "each report was made");
}

/// A refused transfer's report that panics as the thread closes leaves
/// the rest of the close done: the requestor is told, and the last mark
/// comes back.
#[test]
fn a_failing_subscriber_as_the_thread_closes_loses_no_answer() {
    let Some(mut selections) = selections() else {
        return;
    };
    let (requestor, window) = requestor();
    let text: Arc<str> = Arc::from("x".repeat(1 << 20));
    let long = Representation {
        kind: selections.atoms.form(TextForm::Latin1),
        len: text.len(),
        body: Body::Text(TextForm::Latin1, text),
    };
    let heard = selections
        .watch_deletions(window)
        .expect("the connection holds")
        .expect("the server takes the selection");
    selections.pending.marked.push_back(Request {
        event: request(window),
        conversions: vec![converting(Verdict::Incremental(long, heard))],
    });
    let mut failure = FirstPanic::new();
    tracing::subscriber::with_default(PanicsAtEvents, || {
        failure.contain(|| selections.close());
    });
    assert_eq!(told(&requestor), x11rb::NONE, "the transfer is refused");
    assert!(!selections.pending.in_flight, "the last mark came back");
}

/// Only the server's report of the mark's property's new value counts:
/// another client's deletion of that property does not, nor a report of
/// a new value another client sent (`SendEvent`), and the answers the
/// mark covers wait for the mark itself.
#[test]
fn only_the_mark_coming_back_counts() {
    let Some(mut selections) = selections() else {
        return;
    };
    let (_requestor, window) = requestor();
    selections.pending.marked.push_back(Request {
        event: request(window),
        conversions: vec![converting(Verdict::Refused)],
    });
    selections.pending.in_flight = true;
    let changed = |response_type, state| {
        Event::PropertyNotify(xproto::PropertyNotifyEvent {
            response_type,
            sequence: 0,
            window: selections.window,
            atom: selections.atoms.marks[selections.pending.mark],
            time: 0,
            state,
        })
    };
    let reported = xproto::PROPERTY_NOTIFY_EVENT;
    let deleted = changed(reported, Property::DELETE);
    let forged = changed(reported | SENT_EVENT, Property::NEW_VALUE);
    let replaced = changed(reported, Property::NEW_VALUE);
    selections.event(deleted).expect("the connection holds");
    assert_eq!(selections.pending.marked.len(), 1, "a deletion is no mark");
    selections.event(forged).expect("the connection holds");
    assert_eq!(
        selections.pending.marked.len(),
        1,
        "a sent event is no mark"
    );
    selections.event(replaced).expect("the connection holds");
    assert!(selections.pending.marked.is_empty(), "the mark came back");
}

/// A mark that does not come back by its deadline gives way to one
/// bounded round trip, after which the answers it covers are written.
#[test]
fn an_overdue_mark_gives_way_to_a_round_trip() {
    let Some(mut selections) = selections() else {
        return;
    };
    let (_requestor, window) = requestor();
    selections.pending.marked.push_back(Request {
        event: request(window),
        conversions: vec![converting(Verdict::Refused)],
    });
    // In flight, though nothing was sent: no mark will come back.
    selections.pending.in_flight = true;
    let now = Instant::now();
    selections.pending.deadline = Some(now);
    selections
        .check_mark(now + TRANSFER_TIMEOUT)
        .expect("the connection holds");
    // The events the server sent before the round trip's reply are
    // handled as a step handles events.
    selections
        .handle_events(MAX_EVENTS_PER_STEP)
        .expect("the connection holds");
    assert!(
        selections.pending.marked.is_empty(),
        "the answers went out behind the round trip"
    );
    assert!(!selections.pending.in_flight);
}

/// A server that answered a reply late counts as held only until it shows
/// it answers again: an event it sent after the late request ends the
/// hold, so a write whose server time comes in such an event, in the same
/// step, waits for the server's word on its ownership and owns, rather
/// than failing as if the server still held. The grab is on the case's
/// own server.
#[test]
fn a_server_heard_again_after_a_late_reply_is_waited_on() {
    let Some(private) = PrivateServer::start() else {
        return;
    };
    let display = Some(private.display.as_str());
    let mut selections = selections_on(display);
    let (holder, _) = RustConnection::connect(display).expect("the X server answers");
    selections.connection.stream().bound_waits();
    selections.connection.stream().begin_step();
    holder.grab_server().expect("the request is sent");
    holder
        .get_input_focus()
        .expect("the request is sent")
        .reply()
        .expect("the server answers");
    let late = selections
        .connection
        .get_input_focus()
        .expect("the request is sent");
    assert!(
        matches!(
            reply_within(&selections.connection, late).expect("the connection holds"),
            ReplyOutcome::Late
        ),
        "the reply is late while the server is held"
    );
    holder.ungrab_server().expect("the request is sent");
    holder.flush().expect("the request is sent");

    write_clipboard(&mut selections);
    assert!(
        selections.clipboard.ownership.is_some(),
        "the write owns the clipboard"
    );
    assert!(
        !selections
            .diagnostics
            .iter()
            .any(|diagnostic| matches!(diagnostic, Diagnostic::ServerLate)),
        "the server answered the write in time"
    );
}

/// A close already past its deadline still sends what the socket takes at
/// once, and reports the answers it drops rather than failing the
/// connection: a wait past its deadline looks at the socket once more.
#[test]
fn a_close_past_its_deadline_reports_the_answers_it_drops() {
    let Some(mut selections) = selections() else {
        return;
    };
    let (_requestor, window) = requestor();
    selections.pending.unmarked.extend([Request {
        event: request(window),
        conversions: vec![converting(Verdict::Refused)],
    }]);
    let deadline = Instant::now();
    selections.connection.stream().end_by(deadline);
    selections
        .deliver_owed(deadline)
        .expect("the close sends what the socket takes");
    assert!(
        selections
            .diagnostics
            .iter()
            .any(|diagnostic| matches!(diagnostic, Diagnostic::Dropped(1))),
        "the answer dropped is reported"
    );
}

/// A close past its deadline reports the answers it drops before it
/// flushes what is written, so a flush that breaks the connection, on a
/// socket that takes nothing, still leaves them reported. The server is
/// the case's own: another client holds it while the case fills the
/// clipboard's socket, a request waiting in the connection's buffer.
#[test]
fn a_close_whose_flush_breaks_still_reports_the_answers_it_drops() {
    use std::os::fd::AsFd as _;
    use x11rb::wrapper::ConnectionExt as _;

    let Some(private) = PrivateServer::start() else {
        return;
    };
    let display = Some(private.display.as_str());
    let mut selections = selections_on(display);
    let (_requestor, window) = requestor_on(display);
    let (holder, _) = RustConnection::connect(display).expect("the X server answers");
    holder.grab_server().expect("the request is sent");
    holder
        .get_input_focus()
        .expect("the request is sent")
        .reply()
        .expect("the server answers");
    // A request in the connection's buffer, then a socket that takes no
    // more: the held server reads none of it.
    selections
        .connection
        .change_property8(
            xproto::PropMode::REPLACE,
            selections.window,
            xproto::AtomEnum::STRING,
            xproto::AtomEnum::STRING,
            &[0],
        )
        .expect("the request is buffered");
    let chunk = [0_u8; 4096];
    while rustix::io::write(selections.connection.stream().as_fd(), &chunk).is_ok() {}
    // A mark in flight that will not come back, covering one answer.
    selections.pending.marked.extend([Request {
        event: request(window),
        conversions: vec![converting(Verdict::Refused)],
    }]);
    selections.pending.in_flight = true;
    let deadline = Instant::now();
    selections.connection.stream().end_by(deadline);
    let closed = selections.deliver_owed(deadline);
    holder.ungrab_server().expect("the request is sent");
    holder.flush().expect("the request is sent");
    assert!(closed.is_err(), "the flush breaks the connection");
    assert!(
        selections
            .diagnostics
            .iter()
            .any(|diagnostic| matches!(diagnostic, Diagnostic::Dropped(1))),
        "the answer dropped is reported before the flush"
    );
}

/// The close is a step of its own: after a batch holding `Stop`, which
/// waits on no reply, a handler in the close still asks the server what
/// it needs. A `SelectionClear` another client forges is checked against
/// the server, which says the window still owns the clipboard, so the
/// ownership stands. The case's own server.
#[test]
fn the_close_asks_the_server_after_a_batch_that_stops() {
    let Some(private) = PrivateServer::start() else {
        return;
    };
    let display = Some(private.display.as_str());
    let mut selections = selections_on(display);
    selections.connection.stream().bound_waits();
    selections.connection.stream().begin_step();
    write_clipboard(&mut selections);
    assert!(selections.clipboard.ownership.is_some(), "the write owns");

    let (forger, _) = RustConnection::connect(display).expect("the X server answers");
    let forged = xproto::SelectionClearEvent {
        response_type: xproto::SELECTION_CLEAR_EVENT,
        sequence: 0,
        time: x11rb::CURRENT_TIME,
        owner: selections.window,
        selection: selections.clipboard.atom,
    };
    forger
        .send_event(
            false,
            selections.window,
            xproto::EventMask::NO_EVENT,
            forged,
        )
        .expect("the request is sent");
    forger
        .get_input_focus()
        .expect("the request is sent")
        .reply()
        .expect("the server answers");
    selections.connection.stream().stopping();
    selections.close().expect("the connection holds");
    assert!(
        selections.clipboard.ownership.is_some(),
        "the server said the window still owns the clipboard"
    );
}

/// A clear in the batch that stops the thread waits on no reply, and
/// answers as the thread's end does: `Gone`, not a timeout, with no report
/// of a late server, since the server was never waited on. The case's own
/// server, as the clear gives the clipboard up.
#[test]
fn a_clear_in_the_batch_that_stops_the_thread_is_not_asked() {
    let Some(private) = PrivateServer::start() else {
        return;
    };
    let mut selections = selections_on(Some(private.display.as_str()));
    let expiring = ClipboardWrite::text("expiring").expires_after(
        ClipboardExpiry::try_new(std::time::Duration::from_secs(30))
            .expect("thirty seconds expire"),
    );
    selections.clipboard.ownership = Some(SelectionOwnership {
        content: Content::Text(Encodings::new(expiring)),
        time: x11rb::CURRENT_TIME,
    });
    selections.connection.stream().bound_waits();
    selections.connection.stream().begin_step();
    selections.connection.stream().stopping();
    let cleared = selections
        .clear_expired(ExpiredEntry::Any)
        .expect("the connection holds");
    assert_eq!(cleared, ExpiredClear::Failed(ClipboardError::Gone));
    assert!(
        !selections
            .diagnostics
            .iter()
            .any(|diagnostic| matches!(diagnostic, Diagnostic::ServerLate)),
        "no late server is reported"
    );
}

/// A requestor whose window is gone is never answered, since the window
/// that takes its id did not ask; one the server will not let the thread
/// hear for another reason, or does not answer about in time, or that the
/// stopping thread did not ask about, is there and waiting, and is sent a
/// refusal (ICCCM §2.2). The same holds for the
/// selection of its property deletions an `INCR` transfer needs. Xvfb
/// refuses these selections only with `BadWindow`, so the other refusals
/// are fed in at the seam.
#[test]
fn a_requestor_that_cannot_be_heard_is_refused_unless_it_is_gone() {
    let refused = |error_kind| {
        ReplyOutcome::Reply(Err(X11Error {
            error_kind,
            error_code: 0,
            sequence: 0,
            bad_value: 0,
            minor_opcode: 0,
            major_opcode: 2,
            extension_name: None,
            request_name: Some("ChangeWindowAttributes"),
        }))
    };
    let table = [
        ("heard", ReplyOutcome::Reply(Ok(())), Ok(())),
        ("gone", refused(ErrorKind::Window), Err(NotHeard::Gone)),
        ("access", refused(ErrorKind::Access), Err(NotHeard::Refused)),
        ("alloc", refused(ErrorKind::Alloc), Err(NotHeard::Refused)),
        ("late", ReplyOutcome::Late, Err(NotHeard::Refused)),
        (
            "not asked as the thread stops",
            ReplyOutcome::Stopping,
            Err(NotHeard::Refused),
        ),
    ];
    for (case, selected, heard) in table {
        assert_eq!(NotHeard::of(selected), heard, "{case}");
    }
}

/// A time just past the clock's wrap is later than one just before it.
#[test]
fn server_times_order_across_the_wrap() {
    assert!(not_before(0x10, 0xffff_fff0));
    assert!(!not_before(0xffff_fff0, 0x10));
    assert!(not_before(5, 5));
    assert!(not_before(6, 5));
    assert!(!not_before(5, 6));
}

/// An `INCR` read's buffer grows exactly within its limit: past the room
/// taken it at most doubles, and never past [`MAX_TEXT`].
#[test]
fn a_read_buffer_grows_within_the_limit() {
    let mut bytes = Vec::with_capacity(4);
    append(&mut bytes, b"0123456789", MAX_TEXT);
    assert_eq!(bytes.capacity(), 10, "grown to what the chunk needs");
    append(&mut bytes, b"ab", MAX_TEXT);
    assert_eq!(bytes.capacity(), 20, "doubled");
    assert_eq!(bytes, b"0123456789ab");

    let mut bytes = vec![0_u8; MAX_TEXT * 3 / 4];
    append(&mut bytes, b"x", MAX_TEXT);
    assert_eq!(bytes.capacity(), MAX_TEXT, "not doubled past the limit");
}

/// The stamp of a read that timed out does not start the read after it: that
/// one takes its own, by which the names it asked for have come. Neither does
/// a stamp another client sent.
#[test]
fn a_read_takes_no_stamp_but_its_own() {
    let Some(mut selections) = selections() else {
        return;
    };
    let owner = SettlingOwner::new();
    let asks = || {
        let (completion, answer) = owner.pending::<ClipboardPayloadRead>();
        let ask = ClipboardAsk::formats_only(vec![ClipboardFormat::Html]);
        (completion, Reader::Payload(PendingReply::new(answer), ask))
    };
    let stamp = |selections: &Selections, response_type| {
        Event::PropertyNotify(xproto::PropertyNotifyEvent {
            response_type,
            sequence: 0,
            window: selections.window,
            atom: selections.clipboard.read_clock,
            time: 7,
            state: Property::NEW_VALUE,
        })
    };
    let (_first, reader) = asks();
    selections
        .command(Command::Read(Name::Clipboard, reader))
        .expect("the connection holds");
    selections
        .expire(Instant::now() + TRANSFER_TIMEOUT * 2)
        .expect("the connection holds");
    assert!(
        selections.clipboard.reading.is_none(),
        "the first timed out"
    );
    let (_second, reader) = asks();
    selections
        .command(Command::Read(Name::Clipboard, reader))
        .expect("the connection holds");
    let time = |selections: &Selections| {
        let reading = selections.clipboard.reading.as_ref();
        reading.expect("the second read is under way").time
    };
    for (whose, response_type, expected) in [
        (
            "another client's",
            xproto::PROPERTY_NOTIFY_EVENT | SENT_EVENT,
            None,
        ),
        ("the first read's", xproto::PROPERTY_NOTIFY_EVENT, None),
        ("its own", xproto::PROPERTY_NOTIFY_EVENT, Some(7)),
    ] {
        let event = stamp(&selections, response_type);
        selections.event(event).expect("the connection holds");
        assert_eq!(time(&selections), expected, "{whose} stamp");
    }
}

/// Reads of the application's own copy are each answered though the
/// subscriber that hears one is past its limit panics.
#[test]
fn a_failing_subscriber_costs_no_read_of_the_own_copy_its_answer() {
    let Some(mut selections) = selections() else {
        return;
    };
    write_clipboard(&mut selections);
    let owner = SettlingOwner::new();
    let (_refused, past) = owner.pending::<ClipboardPayloadRead>();
    let (mut read, text) = owner.pending::<ClipboardPayloadRead>();
    let ask = |limit| {
        ClipboardAsk::formats_only(vec![ClipboardFormat::Html, ClipboardFormat::Text])
            .with_limits(TransferLimits::default().with_max_bytes(limit))
    };
    selections.clipboard.readers = vec![
        Reader::Payload(PendingReply::new(past), ask(1)),
        Reader::Payload(PendingReply::new(text), ask(100)),
    ];
    let mut failure = FirstPanic::new();
    let (connection, window, _, clipboard) = selections.split(Name::Clipboard);
    tracing::subscriber::with_default(PanicsAtEvents, || {
        failure.contain(|| clipboard.serve(connection, window));
    });
    let answered = owner
        .settle_within(&mut read, std::time::Duration::from_secs(5))
        .expect("the second read is answered")
        .expect("it is not abandoned");
    assert_eq!(
        answered,
        Ok(Some(TransferPayload::Text("owned".to_owned())))
    );
}

/// A write or a read whose names the server did not give in time fails, and
/// takes nothing: the copy that owns the clipboard, another application's or
/// this one's earlier, is as it was. Its stamp was made by another client,
/// and the server is held by a third.
#[test]
fn names_that_come_late_leave_the_clipboard_as_it_was() {
    let Some(private) = PrivateServer::start() else {
        return;
    };
    let display = Some(private.display.as_str());
    let (holder, foreign) = requestor_on(display);
    for own in [false, true] {
        let case = if own {
            "its own copy"
        } else {
            "another's copy"
        };
        let mut selections = selections_on(display);
        let atom = selections.clipboard.atom;
        if own {
            write_clipboard(&mut selections);
        } else {
            holder
                .set_selection_owner(foreign, atom, x11rb::CURRENT_TIME)
                .expect("the request is sent");
        }
        let owner_of = || {
            let asked = holder.get_selection_owner(atom).expect("it is sent");
            asked.reply().expect("the server answers").owner
        };
        let before = owner_of();
        selections.connection.stream().bound_waits();
        selections.connection.stream().begin_step();
        holder.grab_server().expect("the request is sent");
        owner_of();

        let owner = SettlingOwner::new();
        let (mut read, answer) = owner.pending::<ClipboardPayloadRead>();
        if !own {
            selections
                .command(Command::Read(
                    Name::Clipboard,
                    Reader::Payload(
                        PendingReply::new(answer),
                        ClipboardAsk::formats_only(vec![ClipboardFormat::Html]),
                    ),
                ))
                .expect("the connection holds");
        }
        let write = ClipboardWrite::text("late").with(TransferPayload::Html("late".to_owned()));
        selections
            .claim(Name::Clipboard, Content::Text(Encodings::new(write)))
            .expect("the connection holds");
        let clocks = [selections.clipboard.clock, selections.clipboard.read_clock];
        for clock in clocks {
            let event = Event::PropertyNotify(xproto::PropertyNotifyEvent {
                response_type: xproto::PROPERTY_NOTIFY_EVENT,
                sequence: 0,
                window: selections.window,
                atom: clock,
                time: x11rb::CURRENT_TIME,
                state: Property::NEW_VALUE,
            });
            selections.event(event).expect("the connection holds");
        }
        holder.ungrab_server().expect("the request is sent");
        holder.flush().expect("the request is sent");
        selections.connection.stream().begin_step();
        let settled = selections.connection.get_input_focus().expect("it is sent");
        assert!(
            matches!(
                reply_within(&selections.connection, settled),
                Ok(ReplyOutcome::Reply(_))
            ),
            "{case}: the server carried out what the thread asked"
        );

        assert!(
            selections.clipboard.pending.is_none(),
            "{case}: the write ended"
        );
        assert_eq!(owner_of(), before, "{case}: who owns the clipboard");
        assert_eq!(
            selections.clipboard.ownership.is_some(),
            own,
            "{case}: what is served"
        );
        assert!(
            selections.clipboard.reading.is_none(),
            "{case}: no read is left"
        );
        if !own {
            let answered = owner
                .settle_within(&mut read, std::time::Duration::from_secs(5))
                .expect("the read is answered")
                .expect("it is not abandoned");
            assert_eq!(answered, Err(ClipboardError::Timeout), "{case}: the read");
        }
    }
}
