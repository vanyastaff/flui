//! What the application copied outlives it: as the clipboard ends, its text
//! goes to the session's clipboard manager.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use flui_platform::capability::{CompletionSource, OwnerPoster, PendingCompletions};
use flui_platform::transfer::data::{Mime, TransferPayload};
use flui_platform::{ClipboardWrite, ClipboardWritten};
use x11rb::connection::Connection as _;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{self, ConnectionExt as _};
use x11rb::rust_connection::RustConnection;

use super::super::command::Command;
use super::multiple::ReadsMany;
use super::{
    Requestor, STEP, X11Clipboard, atom, clipboard, counted, hold_in_a_command, intern_on,
    offer_primary, owner_of, server,
};
use crate::host::{MAX_CHUNK, NativeClipboard, NativePrimarySelection as _};
use crate::testing::clipboard::SettlingOwner;

/// The targets a manager is asked to save, by name.
const SAVED: [&str; 5] = [
    "text/plain;charset=utf-8",
    "UTF8_STRING",
    "text/plain",
    "STRING",
    "TEXT",
];

/// The text a manager holds, by the target it was read as.
type Saved = BTreeMap<String, String>;

/// `text`, saved as every target.
fn saved_as(text: &str) -> Saved {
    SAVED
        .into_iter()
        .map(|target| (target.to_owned(), text.to_owned()))
        .collect()
}

/// A clipboard manager as GNOME's and Cinnamon's are: a client that owns
/// `CLIPBOARD_MANAGER` and, asked to `SAVE_TARGETS`, reads every target
/// named in one `MULTIPLE` at the time it is asked at, takes the clipboard,
/// and says it is done once it has the last chunk.
struct Manager {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<Vec<Saved>>,
}

impl Manager {
    /// A manager that owns its selection by the time this returns.
    fn start() -> Self {
        Self::reading_every(Duration::ZERO)
    }

    /// One that waits `pace` before it takes each chunk.
    fn reading_every(pace: Duration) -> Self {
        let (connection, window) = owner_of("CLIPBOARD_MANAGER");
        let save_targets = intern_on(&connection, "SAVE_TARGETS");
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let thread = std::thread::spawn(move || {
            let mut saved = Vec::new();
            while !stopped.load(Ordering::Acquire) {
                let Some(event) = connection.poll_for_event().expect("the connection holds") else {
                    std::thread::sleep(Duration::from_millis(1));
                    continue;
                };
                let Event::SelectionRequest(request) = event else {
                    continue;
                };
                assert_eq!(request.target, save_targets, "a manager is asked to save");
                assert_ne!(
                    request.time,
                    x11rb::CURRENT_TIME,
                    "at the time of the copy it takes the clipboard over from"
                );
                saved.push(save(&connection, window, &request, pace));
                connection
                    .send_event(
                        false,
                        request.requestor,
                        xproto::EventMask::NO_EVENT,
                        xproto::SelectionNotifyEvent {
                            response_type: xproto::SELECTION_NOTIFY_EVENT,
                            sequence: 0,
                            time: request.time,
                            requestor: request.requestor,
                            selection: request.selection,
                            target: request.target,
                            property: request.property,
                        },
                    )
                    .expect("the request is sent");
                connection.flush().expect("the request is sent");
            }
            saved
        });
        Self { stop, thread }
    }

    /// The texts the manager was handed.
    fn saved(self) -> Vec<Saved> {
        self.stop.store(true, Ordering::Release);
        self.thread.join().expect("the manager's thread ends")
    }
}

/// Read the targets `request` names from the clipboard into properties of
/// `window` named as they are, and own the clipboard from then on.
fn save(
    connection: &RustConnection,
    window: xproto::Window,
    request: &xproto::SelectionRequestEvent,
    pace: Duration,
) -> Saved {
    let selection = intern_on(connection, "CLIPBOARD");
    let targets = connection
        .get_property(
            false,
            request.requestor,
            request.property,
            xproto::AtomEnum::ATOM,
            0,
            64,
        )
        .expect("the request is sent")
        .reply()
        .expect("the server answers")
        .value32()
        .expect("the targets are atoms")
        .collect::<Vec<xproto::Atom>>();
    let reads = ReadsMany::of(connection, window, selection);
    let pairs = targets
        .iter()
        .flat_map(|target| [*target, *target])
        .collect::<Vec<xproto::Atom>>();
    let Some(answered) = reads.ask(&pairs, request.time, || {}) else {
        return Saved::new();
    };
    connection
        .set_selection_owner(window, selection, request.time)
        .expect("the request is sent");
    let answered = answered
        .as_chunks::<2>()
        .0
        .iter()
        .map(|[_, property]| *property)
        .filter(|property| *property != x11rb::NONE)
        .collect::<Vec<xproto::Atom>>();
    let taken = reads.take(&answered, pace);
    answered
        .iter()
        .zip(taken)
        .filter_map(|(target, taken)| {
            let name = connection
                .get_atom_name(*target)
                .expect("the request is sent")
                .reply()
                .expect("the server answers")
                .name;
            let (_, bytes) = taken?;
            Some((
                String::from_utf8(name).ok()?,
                String::from_utf8(bytes).ok()?,
            ))
        })
        .collect()
}

/// Write `write` to `application`'s clipboard and wait until it owns it.
pub(super) fn copy(application: &X11Clipboard, write: ClipboardWrite) {
    let owner = SettlingOwner::new();
    let (mut written, answer) = owner.pending::<ClipboardWritten>();
    NativeClipboard::write(application, write, answer);
    assert_eq!(
        owner
            .settle_within(&mut written, STEP)
            .expect("the write is answered in time")
            .expect("the write is answered, not abandoned"),
        Ok(())
    );
}

/// The text of an application that exits reaches the clipboard manager
/// whole, one longer than a request included, which goes a chunk at a time;
/// a concealed text is not handed to it, since it would keep the secret.
#[test]
fn a_copy_reaches_the_clipboard_manager_as_its_application_exits() {
    let Some(_server) = server() else {
        return;
    };
    let long = "copied ".repeat(3 * MAX_CHUNK / 7);
    let table = [
        (
            "a short text",
            ClipboardWrite::text("copied"),
            vec![saved_as("copied")],
        ),
        (
            "a text of several chunks",
            ClipboardWrite::text(long.clone()),
            vec![saved_as(&long)],
        ),
        (
            "a text with a long markup and a list of files beside it",
            ClipboardWrite::text("copied")
                .with(TransferPayload::Html(long.clone()))
                .with(TransferPayload::Custom {
                    mime: Mime::new("text/uri-list"),
                    bytes: Arc::from(&b"file:///copied"[..]),
                }),
            vec![{
                let mut saved = saved_as("copied");
                saved.insert("text/html".to_owned(), long.clone());
                saved.insert("text/uri-list".to_owned(), "file:///copied".to_owned());
                saved
            }],
        ),
        (
            "a text with more beside it than a manager reads at once",
            (0..40).fold(ClipboardWrite::text("copied"), |write, at| {
                write.with(TransferPayload::Custom {
                    mime: Mime::new(&format!("x/{at}")),
                    bytes: Arc::from(&b"beside"[..]),
                })
            }),
            vec![{
                let mut saved = saved_as("copied");
                saved.extend((0..27).map(|at| (format!("x/{at}"), "beside".to_owned())));
                saved
            }],
        ),
        (
            "a concealed text",
            ClipboardWrite::text("secret").concealed(),
            vec![],
        ),
    ];
    for (case, write, expected) in table {
        let manager = Manager::start();
        let application = clipboard();
        copy(&application, write);
        drop(application);
        let saved = manager.saved();
        assert!(
            saved == expected,
            "{case}: the manager was handed texts of {:?} bytes",
            saved
                .iter()
                .map(|saved| saved.values().map(String::len).collect::<Vec<_>>())
                .collect::<Vec<_>>()
        );
    }
}

/// A copy the application makes as it exits, in one batch with the thread's
/// stop, takes the clipboard and reaches the clipboard manager; the text it
/// replaces does not, and neither does any when the last copy is concealed.
#[test]
fn a_copy_in_the_batch_that_stops_the_thread_is_the_one_handed_over() {
    let Some(_server) = server() else {
        return;
    };
    let plain = || ClipboardWrite::text("last");
    let table = [
        ("the only copy", None, plain(), true, vec![saved_as("last")]),
        (
            "a newer copy",
            Some("first"),
            plain(),
            true,
            vec![saved_as("last")],
        ),
        (
            "one whose answer fails",
            Some("first"),
            plain(),
            false,
            vec![saved_as("last")],
        ),
        (
            "a newer, concealed copy",
            Some("first"),
            ClipboardWrite::text("secret").concealed(),
            true,
            vec![],
        ),
    ];
    for (case, first, last, heard, expected) in table {
        let manager = Manager::start();
        let application = clipboard();
        if let Some(first) = first {
            copy(&application, ClipboardWrite::text(first));
        }
        // The read that holds the thread finds an offer the application owns.
        offer_primary(&application, counted("selected", &Rc::new(Cell::new(0))));
        let (release, _read) = hold_in_a_command(&application);
        // The owner that hears of the write, or one whose queue fails as the
        // clipboard's thread answers it.
        let settling = SettlingOwner::new();
        let failing = CompletionSource::new(
            OwnerPoster::new(|_| panic!("the owner's queue failed")),
            PendingCompletions::new(),
        );
        let (_written, answer) = if heard {
            settling.pending::<ClipboardWritten>()
        } else {
            failing.pending::<ClipboardWritten>()
        };
        NativeClipboard::write(&application, last, answer);
        application.send(Command::Stop);
        drop(release);
        drop(application);
        assert_eq!(manager.saved(), expected, "{case}");
    }
}

/// What another client does with the clipboard costs the manager nothing: a
/// requestor that holds every transfer and takes no chunk of them does not
/// keep it out, and a manager that takes a second and more over a long text
/// still gets the whole of it, as long as it goes on reading.
#[test]
fn a_manager_that_goes_on_reading_gets_the_whole_text() {
    let Some(_server) = server() else {
        return;
    };
    let long = "copied ".repeat(3 * MAX_CHUNK / 7);
    for (case, writers_held, pace) in [
        ("every transfer held", true, Duration::ZERO),
        ("a slow manager", false, Duration::from_millis(100)),
    ] {
        let manager = Manager::reading_every(pace);
        let application = clipboard();
        copy(&application, ClipboardWrite::text(long.clone()));
        let holder = Requestor::on(None, "CLIPBOARD");
        if writers_held {
            holder.hold_every_writer(&application);
        }
        let ends = Instant::now();
        drop(application);
        let took = ends.elapsed();
        assert!(
            manager.saved() == vec![saved_as(&long)],
            "{case}: every target is saved whole"
        );
        assert!(
            pace.is_zero() || took > Duration::from_secs(1),
            "{case}: the manager took {took:?}, no longer than one that does nothing gets"
        );
    }
}

/// An offer of the primary selection in the batch that stops the thread takes
/// it from nobody, though the clipboard's last copy is still taken for the
/// manager: the closure behind it is gone with the application.
#[test]
fn an_offer_in_the_batch_that_stops_the_thread_takes_nothing() {
    let Some(_server) = server() else {
        return;
    };
    let manager = Manager::start();
    let application = clipboard();
    copy(&application, ClipboardWrite::text("copied"));
    let (release, _read) = hold_in_a_command(&application);
    let (other, window) = owner_of("PRIMARY");
    application.offer(counted("selected", &Rc::new(Cell::new(0))));
    application.send(Command::Stop);
    drop(release);
    drop(application);
    assert_eq!(manager.saved(), vec![saved_as("copied")]);
    let owner = other
        .get_selection_owner(xproto::Atom::from(xproto::AtomEnum::PRIMARY))
        .expect("the request is sent")
        .reply()
        .expect("the server answers")
        .owner;
    assert_eq!(owner, window, "the other client's selection stands");
}

/// A clipboard manager that never answers costs no other client its answer.
/// A request waiting on the owner thread, which is going, is refused while
/// the manager still has its time. So is one for a text that takes a
/// transfer, which the connection would not outlive: nothing of it is
/// written. The manager's silence holds the exit up a second and the close's
/// own time, no longer.
#[test]
fn a_silent_clipboard_manager_costs_no_requestor_its_answer() {
    let Some(_server) = server() else {
        return;
    };
    let (manager, _) = owner_of("CLIPBOARD_MANAGER");
    let mut application = clipboard();
    copy(
        &application,
        ClipboardWrite::text("x".repeat(2 * MAX_CHUNK)),
    );
    offer_primary(&application, counted("selected", &Rc::new(Cell::new(0))));
    let property = atom("FLUI_SILENT_MANAGER");
    let waiting = Requestor::new();
    waiting.send_request(property);
    assert_eq!(
        waiting.heard(),
        Vec::<xproto::Atom>::new(),
        "the request waits on the owner thread"
    );

    application.send(Command::Stop);
    let stopped = Instant::now();
    let deadline = Instant::now() + STEP;
    while !matches!(
        manager.poll_for_event().expect("the connection holds"),
        Some(Event::SelectionRequest(_))
    ) {
        assert!(Instant::now() < deadline, "the manager is asked to save");
        std::thread::sleep(Duration::from_millis(1));
    }
    let late = Requestor::on(None, "CLIPBOARD");
    late.send_request(property);

    for (case, requestor) in [
        ("a request waiting on the owner", &waiting),
        ("a text that takes a transfer", &late),
    ] {
        assert_eq!(
            requestor.answer(&application),
            x11rb::NONE,
            "{case}: refused"
        );
        let written = requestor
            .connection
            .get_property(
                false,
                requestor.window,
                property,
                xproto::AtomEnum::ANY,
                0,
                1,
            )
            .expect("the request is sent")
            .reply()
            .expect("the server answers");
        assert_eq!(written.type_, x11rb::NONE, "{case}: nothing is written");
    }
    let thread = application.thread.take().expect("the thread runs");
    assert!(
        !thread.is_finished(),
        "both are told while the manager still has its time"
    );
    thread.join().expect("the thread ends without a panic");
    let held_up = stopped.elapsed();
    assert!(
        held_up < Duration::from_millis(1300) + Duration::from_secs(1),
        "the silent manager held the exit up for {held_up:?}"
    );
}
