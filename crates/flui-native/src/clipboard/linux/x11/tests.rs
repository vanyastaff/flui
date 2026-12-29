//! The X11 clipboard against a real X server: two clipboards, each on a
//! connection and a thread of its own, exchange the selections through it
//! as two applications would.
//!
//! CI runs the crate's tests under `xvfb-run`, which sets `DISPLAY`; the
//! tests skip without it.

use flui_foundation::sync::{CrossThreadMutex, CrossThreadMutexGuard};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use flui_platform::capability::{
    Completion, CompletionSource, OwnerJob, OwnerPoster, OwnerRetired, OwnerScope,
    PendingCompletions, Resolver,
};
use flui_platform::transfer::data::{TransferLimits, TransferPayload};
use flui_platform::{
    ClipboardAsk, ClipboardError, ClipboardExpiry, ClipboardFormat, ClipboardPayloadRead,
    ClipboardRead, ClipboardWrite,
};
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{self, ConnectionExt as _};
use x11rb::rust_connection::RustConnection;

use super::X11Clipboard;
use crate::clipboard::text::{CONCEALED_HINT, CONCEALED_HINT_VALUE};
use crate::host::{ExpiredClear, ExpiredEntry, NativeClipboard, NativePrimarySelection};
use crate::owner::linux::x11::LoopClipboard as _;
use crate::testing::clipboard::{a_concealed_write_stays_out_of_history, write_unobserved};

mod hand_over;
mod multiple;
mod rich;

/// How long a read may take before the case fails.
const STEP: Duration = Duration::from_secs(10);

/// The selection is the server's, one for every client: the cases take
/// turns at it. The connection held here keeps the server from resetting
/// between cases, as Xvfb does once its last client leaves.
static SERVER: CrossThreadMutex<Option<RustConnection>> = CrossThreadMutex::new(None);

/// The server's selection for this case alone, or `None` with no X server
/// to run against.
fn server() -> Option<CrossThreadMutexGuard<'static, Option<RustConnection>>> {
    let present = std::env::var_os("DISPLAY").is_some_and(|display| !display.is_empty());
    if !present {
        eprintln!("skipped: no X server (DISPLAY is not set); CI runs this under xvfb-run");
        return None;
    }
    let mut server = SERVER.lock();
    if server.is_none() {
        let (connection, _) = RustConnection::connect(None).expect("the X server answers");
        *server = Some(connection);
    }
    Some(server)
}

/// A clipboard whose owner's loop is the case itself: it turns by calling
/// `deliver` while it waits, so the wake has nothing to ring.
fn clipboard() -> X11Clipboard {
    X11Clipboard::start(Box::new(|| {})).expect("the X server answers")
}

/// [`clipboard`] on the X server `display` names.
fn clipboard_on(display: &str) -> X11Clipboard {
    X11Clipboard::start_on(Some(display), Box::new(|| {})).expect("the X server answers")
}

/// An X server of the case's own, for a case that holds its server with a
/// grab: on the run's shared display that would freeze every other test's
/// client, which nextest runs in processes of their own beside it. Xvfb
/// from the kit ([`flui_platform::testing::xvfb`]), ended as it drops;
/// `None` without Xvfb installed. One at a time in a process: two started
/// at once may try the same number, and the one that loses it can still be
/// starting as the other answers its probe.
pub(super) struct PrivateServer {
    server: std::process::Child,
    pub(super) display: String,
    _one_at_a_time: CrossThreadMutexGuard<'static, ()>,
}

impl PrivateServer {
    pub(super) fn start() -> Option<Self> {
        static STARTED: CrossThreadMutex<()> = CrossThreadMutex::new(());
        let one_at_a_time = STARTED.lock();
        let started = flui_platform::testing::xvfb::start(|command| {
            command.args(["-screen", "0", "640x480x24"]);
        });
        match started {
            Ok((server, display)) => Some(Self {
                server,
                display,
                _one_at_a_time: one_at_a_time,
            }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                eprintln!("skipped: no Xvfb to start a server of the case's own");
                None
            }
            Err(error) => panic!("Xvfb starts: {error}"),
        }
    }
}

impl Drop for PrivateServer {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

/// The completions a read answers through, settled by hand as an
/// application's runtime settles them.
struct Answers {
    queue: Arc<CrossThreadMutex<Vec<OwnerJob>>>,
    pending: PendingCompletions,
    source: CompletionSource,
}

impl Answers {
    fn new() -> Self {
        let queue = Arc::new(CrossThreadMutex::new(Vec::new()));
        let sink = Arc::clone(&queue);
        let poster = OwnerPoster::new(move |job| {
            sink.lock().push(job);
            Ok(())
        });
        let pending = PendingCompletions::new();
        Self {
            queue,
            source: CompletionSource::new(poster, pending.clone()),
            pending,
        }
    }

    /// Read `clipboard`, waiting for its answer.
    fn read(&self, clipboard: &dyn NativeClipboard) -> Option<Arc<str>> {
        self.read_with(
            |answer| NativeClipboard::read_text(clipboard, answer),
            || {},
        )
    }

    /// Read the primary selection through `reader`, turning the loops of
    /// `owners` while it waits.
    fn read_primary(&self, reader: &X11Clipboard, owners: &[&X11Clipboard]) -> Option<Arc<str>> {
        self.read_with(
            |answer| NativePrimarySelection::read_text(reader, answer),
            || owners.iter().for_each(|owner| owner.deliver()),
        )
    }

    /// Start a read with `start` and wait for its text, calling `turn` for
    /// the owners' loops meanwhile.
    fn read_with(
        &self,
        start: impl FnOnce(Resolver<ClipboardRead>),
        turn: impl FnMut(),
    ) -> Option<Arc<str>> {
        self.answered(start, turn).expect("the X11 read succeeds")
    }

    /// Read `clipboard` by format, waiting for its answer.
    fn read_formats(
        &self,
        clipboard: &dyn NativeClipboard,
        ask: ClipboardAsk,
    ) -> ClipboardPayloadRead {
        self.answered(|answer| clipboard.read(ask, answer), || {})
    }

    /// Start a request with `start` and wait for its answer, calling `turn`
    /// for the owners' loops meanwhile.
    fn answered<T: Send + 'static>(
        &self,
        start: impl FnOnce(Resolver<T>),
        mut turn: impl FnMut(),
    ) -> T {
        let (mut completion, resolver): (Completion<T>, _) = self.source.pending::<T>();
        start(resolver);
        let deadline = Instant::now() + STEP;
        loop {
            turn();
            let jobs = std::mem::take(&mut *self.queue.lock());
            let scope = OwnerScope::new(&self.pending);
            for job in jobs {
                job.run(&scope);
            }
            if let Some(outcome) = completion.poll() {
                return outcome.expect("the read is answered, not abandoned");
            }
            assert!(Instant::now() < deadline, "timed out waiting for the read");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// A read by format takes the text another connection offers, whatever else
/// it asked for first; one over its byte limit is refused, and one that asks
/// for no text answers nothing.
#[test]
fn a_read_by_format_answers_the_text_within_its_limit() {
    let Some(_server) = server() else {
        return;
    };
    let answers = Answers::new();
    let owner = clipboard();
    let reader = clipboard();
    write_unobserved(&owner, ClipboardWrite::text("twelve bytes".to_owned()));
    // The owner's own read is served after its write, so the selection is
    // taken once it answers.
    assert_eq!(answers.read(&owner).as_deref(), Some("twelve bytes"));

    let rich = || ClipboardAsk::formats_only(vec![ClipboardFormat::Html, ClipboardFormat::Text]);
    for clipboard in [&owner, &reader] {
        for limit in [u64::MAX, 12] {
            let limits = TransferLimits::default().with_max_bytes(limit);
            let read = answers.read_formats(clipboard, rich().with_limits(limits));
            assert!(
                matches!(&read, Ok(Some(TransferPayload::Text(text))) if text == "twelve bytes"),
                "{read:?} under a limit of {limit}"
            );
        }
        let limits = TransferLimits::default().with_max_bytes(11);
        let read = answers.read_formats(clipboard, rich().with_limits(limits));
        assert!(matches!(read, Err(ClipboardError::TooLarge)), "{read:?}");
        let read = answers.read_formats(
            clipboard,
            ClipboardAsk::formats_only(vec![ClipboardFormat::Html]),
        );
        assert!(matches!(read, Ok(None)), "{read:?}");
    }
}

/// One clipboard writes and reads its own text back; a second reads that
/// text through the server and writes its own, which the first then reads.
#[test]
fn the_clipboard_crosses_between_connections() {
    let Some(_server) = server() else {
        return;
    };
    let answers = Answers::new();
    let first = clipboard();
    let second = clipboard();

    write_unobserved(&first, ClipboardWrite::text("from the first".to_owned()));
    assert_eq!(answers.read(&first).as_deref(), Some("from the first"));
    assert_eq!(answers.read(&second).as_deref(), Some("from the first"));

    write_unobserved(&second, ClipboardWrite::text("от второго".to_owned()));
    // The second owns it once its write took: until then a read of the first
    // may still answer its own text.
    let deadline = Instant::now() + STEP;
    while answers.read(&first).as_deref() != Some("от второго") {
        assert!(
            Instant::now() < deadline,
            "the first never read the second's text"
        );
    }
}

/// Text larger than one request crosses whole, in `INCR` chunks.
#[test]
fn a_large_selection_crosses_in_chunks() {
    let Some(_server) = server() else {
        return;
    };
    let answers = Answers::new();
    let owner = clipboard();
    let reader = clipboard();
    let text: String = (0..300_000_u32)
        .map(|at| char::from(b'a' + u8::try_from(at % 26).expect("BUG: below 26")))
        .chain("конец".chars())
        .collect();

    write_unobserved(&owner, ClipboardWrite::text(text.clone()));
    assert_eq!(answers.read(&owner).as_deref(), Some(text.as_str()));
    assert_eq!(answers.read(&reader).as_deref(), Some(text.as_str()));
}

/// A selection nobody owns reads as nothing, and the read does not wait
/// for its timeout.
#[test]
fn a_selection_nobody_owns_reads_as_nothing() {
    let Some(_server) = server() else {
        return;
    };
    let (connection, _) = RustConnection::connect(None).expect("the X server answers");
    let clipboard_atom = connection
        .intern_atom(false, b"CLIPBOARD")
        .expect("the request is sent")
        .reply()
        .expect("the server answers")
        .atom;
    // Whoever owns it now lets go: no window owns it.
    connection
        .set_selection_owner(x11rb::NONE, clipboard_atom, x11rb::CURRENT_TIME)
        .expect("the request is sent");
    connection.flush().expect("the request is sent");
    connection
        .get_selection_owner(clipboard_atom)
        .expect("the request is sent")
        .reply()
        .expect("the server answers");

    let answers = Answers::new();
    let reader = clipboard();
    let started = Instant::now();
    assert_eq!(answers.read(&reader), None);
    assert!(
        started.elapsed() < crate::host::TRANSFER_TIMEOUT,
        "a refused conversion answers at once"
    );
}

/// A read sent right after a write answers the written text, not the one
/// the clipboard owned before, though both reach its thread together.
#[test]
fn a_read_after_a_write_answers_the_write() {
    let Some(_server) = server() else {
        return;
    };
    let answers = Answers::new();
    let clipboard = clipboard();
    write_unobserved(&clipboard, ClipboardWrite::text("before".to_owned()));
    assert_eq!(answers.read(&clipboard).as_deref(), Some("before"));
    for round in 0..20 {
        let text = format!("after {round}");
        write_unobserved(&clipboard, ClipboardWrite::text(text.clone()));
        assert_eq!(answers.read(&clipboard), Some(Arc::from(text)));
    }
}

/// `owner` offers `text` as the primary selection, and the case waits until
/// the server names an owner: the offer is the application's at once, but its
/// thread takes the selection at the server's next stamp, and a read sent
/// before reaches whoever owned it then. Whoever owned it is let go first.
fn offer_primary(owner: &X11Clipboard, text: Rc<dyn Fn() -> Option<String>>) {
    offer_primary_on(None, owner, text);
}

/// [`offer_primary`] on the X server `display` names.
fn offer_primary_on(
    display: Option<&str>,
    owner: &X11Clipboard,
    text: Rc<dyn Fn() -> Option<String>>,
) {
    let (connection, _) = RustConnection::connect(display).expect("the X server answers");
    let primary = xproto::Atom::from(xproto::AtomEnum::PRIMARY);
    connection
        .set_selection_owner(x11rb::NONE, primary, x11rb::CURRENT_TIME)
        .expect("the request is sent");
    connection
        .get_input_focus()
        .expect("the request is sent")
        .reply()
        .expect("the server answers");
    owner.offer(text);
    let deadline = Instant::now() + STEP;
    while connection
        .get_selection_owner(primary)
        .expect("the request is sent")
        .reply()
        .expect("the server answers")
        .owner
        == x11rb::NONE
    {
        assert!(
            Instant::now() < deadline,
            "the offer never took the primary selection"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}
/// A closure over `text` that counts how often it is asked.
fn counted(text: &str, asked: &Rc<Cell<u32>>) -> Rc<dyn Fn() -> Option<String>> {
    let text = text.to_owned();
    let asked = Rc::clone(asked);
    Rc::new(move || {
        asked.set(asked.get() + 1);
        Some(text.clone())
    })
}

/// The application's primary selection is asked for its text only when it
/// is read: by another client through the server, at the owner's turn, and
/// by the application itself at once.
#[test]
fn the_primary_selection_is_asked_only_when_read() {
    let Some(_server) = server() else {
        return;
    };
    let answers = Answers::new();
    let owner = clipboard();
    let reader = clipboard();
    let asked = Rc::new(Cell::new(0));

    offer_primary(&owner, counted("selected", &asked));
    assert!(owner.owns());
    assert_eq!(asked.get(), 0, "an offer asks nothing");
    assert_eq!(
        answers.read_primary(&reader, &[&owner]).as_deref(),
        Some("selected")
    );
    assert_eq!(asked.get(), 1);
    assert_eq!(
        answers.read_primary(&owner, &[]).as_deref(),
        Some("selected")
    );
    assert_eq!(asked.get(), 2);
}

/// Another client's selection takes the primary selection from the
/// application's offer, whose closure is dropped at the owner's next turn.
#[test]
fn another_selection_takes_the_primary_from_the_offer() {
    let Some(_server) = server() else {
        return;
    };
    let answers = Answers::new();
    let first = clipboard();
    let second = clipboard();
    let asked = Rc::new(Cell::new(0));
    let first_text = counted("from the first", &asked);
    let held = Rc::downgrade(&first_text);

    offer_primary(&first, first_text);
    assert_eq!(
        answers.read_primary(&second, &[&first]).as_deref(),
        Some("from the first")
    );
    second.offer(counted("from the second", &asked));
    let deadline = Instant::now() + STEP;
    while first.owns() {
        assert!(
            Instant::now() < deadline,
            "the first never heard its selection was taken"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    first.deliver();
    assert_eq!(held.strong_count(), 0, "the turn drops the taken closure");
    assert_eq!(
        answers.read_primary(&first, &[&second]).as_deref(),
        Some("from the second")
    );
}

/// A withdrawn offer leaves no primary selection: a read answers nothing,
/// and does not wait for its timeout.
#[test]
fn a_withdrawn_offer_reads_as_nothing() {
    let Some(_server) = server() else {
        return;
    };
    let answers = Answers::new();
    let owner = clipboard();
    let reader = clipboard();
    let asked = Rc::new(Cell::new(0));

    offer_primary(&owner, counted("selected", &asked));
    assert_eq!(
        answers.read_primary(&reader, &[&owner]).as_deref(),
        Some("selected")
    );
    owner.withdraw();
    assert!(!owner.owns());
    let started = Instant::now();
    assert_eq!(answers.read_primary(&reader, &[&owner]), None);
    assert!(started.elapsed() < crate::host::TRANSFER_TIMEOUT);
    assert_eq!(asked.get(), 1, "a withdrawn offer is not asked");
}

/// An offer withdrawn before it owns the primary selection lets go of the
/// older offer it replaced, which owned it: no client goes on asking the
/// application for text it no longer offers.
#[test]
fn withdrawing_a_replacement_lets_go_of_the_offer_it_replaced() {
    let Some(server) = server() else {
        return;
    };
    let server = server.as_ref().expect("the server's connection is held");
    let answers = Answers::new();
    let owner = clipboard();
    let reader = clipboard();
    let asked = Rc::new(Cell::new(0));

    offer_primary(&owner, counted("first", &asked));
    assert_eq!(
        answers.read_primary(&reader, &[&owner]).as_deref(),
        Some("first")
    );
    owner.offer(counted("second", &asked));
    owner.withdraw();
    let primary = server
        .intern_atom(false, b"PRIMARY")
        .expect("the request is sent")
        .reply()
        .expect("the server answers")
        .atom;
    let deadline = Instant::now() + STEP;
    loop {
        let held = server
            .get_selection_owner(primary)
            .expect("the request is sent")
            .reply()
            .expect("the server answers")
            .owner;
        if held == x11rb::NONE {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the replaced offer still owns the primary selection"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A closure that fails while another client reads the selection answers
/// that client with nothing at once, and its failure goes on from the turn.
#[test]
fn a_failing_selection_answers_its_reader_with_nothing() {
    let Some(_server) = server() else {
        return;
    };
    let answers = Answers::new();
    let owner = clipboard();
    let reader = clipboard();
    offer_primary(&owner, Rc::new(|| panic!("the selection failed")));

    let failure = std::cell::RefCell::new(None);
    let started = Instant::now();
    let read = answers.read_with(
        |answer| NativePrimarySelection::read_text(&reader, answer),
        || {
            let turn = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| owner.deliver()));
            if let Err(payload) = turn {
                failure.borrow_mut().get_or_insert(payload);
            }
        },
    );
    assert_eq!(read, None);
    assert!(
        started.elapsed() < crate::host::TRANSFER_TIMEOUT,
        "the reader is answered as the closure fails, not at the timeout"
    );
    let failure = failure.into_inner().expect("the turn failed");
    assert_eq!(
        flui_foundation::panic::payload_text(&*failure),
        Some("the selection failed")
    );
}

/// A client that owns `CLIPBOARD` and never answers, so reads of it wait;
/// it owns the selection while the connection lives.
fn silent_owner() -> RustConnection {
    owner_of("CLIPBOARD").0
}

/// A client that owns the selection `name`, and its window.
fn owner_of(name: &str) -> (RustConnection, xproto::Window) {
    let (owner, screen) = RustConnection::connect(None).expect("the X server answers");
    let root = owner.setup().roots[screen].root;
    let window = owner.generate_id().expect("an id");
    owner
        .create_window(
            x11rb::COPY_DEPTH_FROM_PARENT,
            window,
            root,
            0,
            0,
            1,
            1,
            0,
            x11rb::protocol::xproto::WindowClass::INPUT_ONLY,
            x11rb::COPY_FROM_PARENT,
            &x11rb::protocol::xproto::CreateWindowAux::new(),
        )
        .expect("the request is sent");
    let selection = intern_on(&owner, name);
    owner
        .set_selection_owner(window, selection, x11rb::CURRENT_TIME)
        .expect("the request is sent");
    owner
        .get_selection_owner(selection)
        .expect("the request is sent")
        .reply()
        .expect("the server answers");
    (owner, window)
}

/// Past [`MAX_READERS`](crate::clipboard::linux::MAX_READERS) reads waiting, a
/// read is refused at once rather than queue behind them; the reads
/// waiting go on waiting.
#[test]
fn a_read_past_the_waiting_limit_is_refused_at_once() {
    let Some(_server) = server() else {
        return;
    };
    let _owner = silent_owner();
    let answers = Answers::new();
    let reader = clipboard();
    let mut waiting: Vec<Completion<ClipboardRead>> = Vec::new();
    for _ in 0..crate::clipboard::linux::MAX_READERS {
        let (completion, resolver) = answers.source.pending::<ClipboardRead>();
        NativeClipboard::read_text(&reader, resolver);
        waiting.push(completion);
    }
    let (mut past, resolver) = answers.source.pending::<ClipboardRead>();
    NativeClipboard::read_text(&reader, resolver);
    let deadline = Instant::now() + crate::host::TRANSFER_TIMEOUT / 2;
    let outcome = loop {
        let jobs = std::mem::take(&mut *answers.queue.lock());
        let scope = OwnerScope::new(&answers.pending);
        for job in jobs {
            job.run(&scope);
        }
        if let Some(outcome) = past.poll() {
            break outcome;
        }
        assert!(
            Instant::now() < deadline,
            "the read past the limit waited with the others"
        );
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(
        outcome.expect("the read is answered"),
        Err(ClipboardError::Unavailable)
    );
    for completion in &mut waiting {
        assert!(completion.poll().is_none(), "a waiting read was answered");
    }
}

/// Set in the child process a teardown case runs in.
const CHILD: &str = "FLUI_X11_CLIPBOARD_TEARDOWN_CHILD";

/// Run `case` in a child of this test binary: a second panic during an
/// unwind aborts the process, which only a child can report.
fn in_child(test: &str, case: impl FnOnce()) {
    if std::env::var_os(CHILD).is_some() {
        case();
        return;
    }
    let path = module_path!()
        .split_once("::")
        .map_or(module_path!(), |(_, path)| path);
    let output = std::process::Command::new(std::env::current_exe().expect("the test binary"))
        .args(["--exact", &format!("{path}::{test}"), "--test-threads=1"])
        .env(CHILD, "1")
        .output()
        .expect("the child runs");
    assert!(
        output.status.success(),
        "the child failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Reads still waiting when the clipboard drops are each abandoned, though
/// the abandonment of the first fails: the thread contains each.
#[test]
fn reads_waiting_at_the_end_are_each_abandoned() {
    let Some(_server) = server() else {
        return;
    };
    in_child("reads_waiting_at_the_end_are_each_abandoned", || {
        let _owner = silent_owner();
        let posts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = Arc::clone(&posts);
        let poster = OwnerPoster::new(move |_| {
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            panic!("the owner's queue failed")
        });
        let source = CompletionSource::new(poster, PendingCompletions::new());
        let reader = clipboard();
        let (_first, answer) = source.pending::<ClipboardRead>();
        NativeClipboard::read_text(&reader, answer);
        let (_second, answer) = source.pending::<ClipboardRead>();
        NativeClipboard::read_text(&reader, answer);
        drop(reader);
        assert_eq!(
            posts.load(std::sync::atomic::Ordering::SeqCst),
            2,
            "each waiting read is abandoned"
        );
    });
}

/// The application's own read of its selection, whose closure fails, keeps
/// that failure though the owner's queue fails too as the read is answered:
/// the answer is posted under containment of its own, not dropped during the
/// unwind, where a second panic would abort.
#[test]
fn an_own_read_whose_selection_fails_keeps_the_first_failure() {
    let Some(_server) = server() else {
        return;
    };
    in_child(
        "an_own_read_whose_selection_fails_keeps_the_first_failure",
        || {
            let posts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let counted = Arc::clone(&posts);
            let poster = OwnerPoster::new(move |_| {
                counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                panic!("the owner's queue failed")
            });
            let source = CompletionSource::new(poster, PendingCompletions::new());
            let owner = clipboard();
            owner.offer(Rc::new(|| panic!("the selection failed")));
            let (_completion, answer) = source.pending::<ClipboardRead>();
            let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                NativePrimarySelection::read_text(&owner, answer);
            }))
            .expect_err("the read fails");
            assert_eq!(
                flui_foundation::panic::payload_text(&*failure),
                Some("the selection failed")
            );
            assert_eq!(
                posts.load(std::sync::atomic::Ordering::SeqCst),
                1,
                "the read is answered once"
            );
        },
    );
}

/// Another client asking for a selection into a window of its own, as a
/// terminal or an editor pasting it does.
struct Requestor {
    connection: RustConnection,
    root: xproto::Window,
    window: xproto::Window,
    selection: xproto::Atom,
    utf8: xproto::Atom,
    incr: xproto::Atom,
    targets: xproto::Atom,
}

impl Requestor {
    /// A requestor of the primary selection on the run's X server.
    fn new() -> Self {
        Self::on(None, "PRIMARY")
    }

    /// A requestor of the selection `selection` names, on the X server
    /// `display` names (`DISPLAY`'s when `None`).
    fn on(display: Option<&str>, selection: &str) -> Self {
        let (connection, screen) = RustConnection::connect(display).expect("the X server answers");
        let root = connection.setup().roots[screen].root;
        let window = connection.generate_id().expect("an id");
        let [selection, utf8, incr, targets] =
            [selection, "UTF8_STRING", "INCR", "TARGETS"].map(|name| intern_on(&connection, name));
        let requestor = Self {
            connection,
            root,
            window,
            selection,
            utf8,
            incr,
            targets,
        };
        requestor.make_window();
        requestor
    }

    /// The atom `name` names on the requestor's server.
    fn atom(&self, name: &str) -> xproto::Atom {
        intern_on(&self.connection, name)
    }

    /// Make the window under its id.
    fn make_window(&self) {
        self.connection
            .create_window(
                x11rb::COPY_DEPTH_FROM_PARENT,
                self.window,
                self.root,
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
    }

    /// Destroy the window and make another under the same id, as the server
    /// gives a gone client's ids to the next one, and wait until the server
    /// has done both.
    fn replace_window(&self) {
        self.connection
            .destroy_window(self.window)
            .expect("the request is sent");
        self.make_window();
        self.round_trip();
    }

    /// Wait until what other clients select on the window is `mask`: the
    /// clipboard's thread selects it after the answers it sends, so a
    /// release may reach the server a moment after the answer.
    fn wait_until_heard_as(&self, mask: xproto::EventMask, what: &str) {
        let deadline = Instant::now() + STEP;
        loop {
            let heard = self
                .connection
                .get_window_attributes(self.window)
                .expect("the request is sent")
                .reply()
                .expect("the server answers")
                .all_event_masks;
            if heard == mask {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "{what}: the window is heard as {heard:?}, not {mask:?}"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Wait until the server has carried out every request sent so far.
    fn round_trip(&self) {
        self.connection
            .get_input_focus()
            .expect("the request is sent")
            .reply()
            .expect("the server answers");
    }

    /// Ask `owner` for the text into `property` and wait for the answer,
    /// turning the owner's loop meanwhile: the property it names, `NONE`
    /// when it refused.
    fn ask(&self, owner: &X11Clipboard, property: xproto::Atom) -> xproto::Atom {
        self.send_request(property);
        self.answer(owner)
    }

    /// Wait for the next answer the window hears, turning `owner`'s loop
    /// meanwhile: the property it names, `NONE` for a refusal.
    fn answer(&self, owner: &X11Clipboard) -> xproto::Atom {
        self.answer_within(owner, STEP)
    }

    /// [`Self::answer`], waiting at most `patience`.
    fn answer_within(&self, owner: &X11Clipboard, patience: Duration) -> xproto::Atom {
        use x11rb::protocol::Event;

        let deadline = Instant::now() + patience;
        loop {
            owner.deliver();
            while let Some(event) = self
                .connection
                .poll_for_event()
                .expect("the connection holds")
            {
                if let Event::SelectionNotify(notify) = event {
                    return notify.property;
                }
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for the answer"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Ask for the text into `property`, waiting for nothing.
    fn send_request(&self, property: xproto::Atom) {
        self.convert(self.utf8, property);
    }

    /// Ask for the selection as `target` into `property`, waiting for
    /// nothing.
    fn convert(&self, target: xproto::Atom, property: xproto::Atom) {
        self.connection
            .convert_selection(
                self.window,
                self.selection,
                target,
                property,
                x11rb::CURRENT_TIME,
            )
            .expect("the request is sent");
        self.connection.flush().expect("the request is sent");
    }

    /// Wait until the clipboard's thread has heard every request sent
    /// before, without turning the owner's loop: a request for `TARGETS`,
    /// which the thread answers as it hears it, after the requests that came
    /// first. The properties of the answers heard before its own.
    fn heard(&self) -> Vec<xproto::Atom> {
        use x11rb::protocol::Event;

        self.convert(self.targets, self.atom("FLUI_TARGETS"));
        let mut before = Vec::new();
        let deadline = Instant::now() + STEP;
        loop {
            while let Some(event) = self
                .connection
                .poll_for_event()
                .expect("the connection holds")
            {
                if let Event::SelectionNotify(notify) = event {
                    if notify.target == self.targets {
                        return before;
                    }
                    before.push(notify.property);
                }
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for the TARGETS answer"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Start every `INCR` transfer `owner` writes at once, and never take a
    /// chunk of them: they stay held.
    fn hold_every_writer(&self, owner: &X11Clipboard) {
        for held in 0..crate::host::MAX_TRANSFERS {
            let property = self.atom(&format!("FLUI_HELD_{held}"));
            assert_eq!(
                self.ask(owner, property),
                property,
                "transfer {held} starts"
            );
            let announced = self
                .connection
                .get_property(false, self.window, property, self.incr, 0, 1)
                .expect("the request is sent")
                .reply()
                .expect("the server answers");
            assert_eq!(announced.type_, self.incr, "transfer {held} goes INCR");
        }
    }
}

/// While a requestor holds every `INCR` transfer, its further requests for
/// the primary selection are refused without asking the application's
/// closure: holding the writers and asking again costs the application no
/// work.
#[test]
fn requests_while_every_transfer_is_held_do_not_ask_the_selection() {
    let Some(_server) = server() else {
        return;
    };
    let owner = clipboard();
    let asked = Rc::new(Cell::new(0));
    // Longer than one request: each answer is an `INCR` transfer.
    offer_primary(&owner, counted(&"x".repeat(1 << 20), &asked));

    let requestor = Requestor::new();
    requestor.hold_every_writer(&owner);
    let writers = u32::try_from(crate::host::MAX_TRANSFERS).expect("a few writers");
    assert_eq!(asked.get(), writers);

    for refused in 0..3 {
        let property = atom(&format!("FLUI_REFUSED_{refused}"));
        assert_eq!(
            requestor.ask(&owner, property),
            x11rb::NONE,
            "request {refused} is refused"
        );
    }
    assert_eq!(asked.get(), writers, "the refused requests ask nothing");
}

/// A requestor that goes (it crashes, or is killed) keeps the next client
/// waiting for nothing: the `INCR` transfers it held end as its window goes,
/// not at their timeout, and the next client is answered at once with its own
/// answer, whether the gone one's requests were under way or still waiting on
/// the owner thread. Whether the next client's window takes the gone one's
/// id is the server's choice here;
/// `a_window_that_takes_a_gone_requestors_id_hears_only_its_own_answer` makes
/// it take the id.
#[test]
fn a_requestor_that_goes_lets_go_of_its_transfers() {
    #[derive(Debug, Clone, Copy)]
    enum Goes {
        /// After every transfer it asked for started.
        MidTransfer,
        /// After it asked, before the owner's turn answered.
        BeforeTheAnswer,
    }

    let Some(_server) = server() else {
        return;
    };
    for goes in [Goes::MidTransfer, Goes::BeforeTheAnswer] {
        let owner = clipboard();
        let asked = Rc::new(Cell::new(0));
        offer_primary(&owner, counted(&"x".repeat(1 << 20), &asked));

        let gone = Requestor::new();
        match goes {
            Goes::MidTransfer => gone.hold_every_writer(&owner),
            Goes::BeforeTheAnswer => {
                // Twice the writers: one asked before the thread holds the
                // offer is refused at once, and enough are left to hold
                // every writer were a gone requestor's transfer started.
                for held in 0..2 * crate::host::MAX_TRANSFERS {
                    gone.send_request(atom(&format!("FLUI_HELD_{held}")));
                }
                // Each heard while its window lived: the thread hears the
                // window's end, not a window that took its id meanwhile.
                gone.heard();
            }
        }
        let window = gone.window;
        drop(gone);
        // Asked before the next requestor connects, by a client that makes
        // no window: the server may give the next client the range of ids
        // the gone one had, and its window the same id.
        let (probe, _) = RustConnection::connect(None).expect("the X server answers");
        let deadline = Instant::now() + STEP;
        while probe
            .get_window_attributes(window)
            .expect("the request is sent")
            .reply()
            .is_ok()
        {
            assert!(
                Instant::now() < deadline,
                "{goes:?}: the requestor's window outlived its connection"
            );
            std::thread::sleep(Duration::from_millis(2));
        }

        let next = Requestor::new();
        let started = Instant::now();
        let property = atom("FLUI_AFTER");
        assert_eq!(
            next.ask(&owner, property),
            property,
            "{goes:?}: the next is served"
        );
        assert!(
            started.elapsed() < crate::host::TRANSFER_TIMEOUT,
            "{goes:?}: served at once, not at a transfer's timeout"
        );
    }
}

/// A requestor whose window goes while its request waits on the owner
/// thread is never answered, though a window that takes the gone one's id
/// asks before the answer is written, as a client the server gives a gone
/// one's ids does: that window hears only its own answer, whole or `INCR`.
/// The case makes the window under the same id itself, while the clipboard's
/// thread is held in a command, so the owner thread's text for the gone
/// window's request reaches the thread before the window's end does. The
/// thread hears of a requestor's window only what waits on it needs.
#[test]
fn a_window_that_takes_a_gone_requestors_id_hears_only_its_own_answer() {
    let Some(_server) = server() else {
        return;
    };
    for (text, incremental) in [("selected".to_owned(), false), ("x".repeat(1 << 20), true)] {
        let owner = clipboard();
        let asked = Rc::new(Cell::new(0));
        offer_primary(&owner, counted(&text, &asked));
        let requestor = Requestor::new();
        let gone = atom("FLUI_GONE");
        requestor.send_request(gone);
        assert_eq!(
            requestor.heard(),
            Vec::<xproto::Atom>::new(),
            "the request waits on the owner thread"
        );
        requestor.wait_until_heard_as(
            xproto::EventMask::STRUCTURE_NOTIFY,
            "a waiting request hears only the window's end",
        );

        let (release, _read) = hold_in_a_command(&owner);
        requestor.replace_window();
        let after = atom("FLUI_AFTER");
        requestor.send_request(after);
        requestor.round_trip();
        // The text for the gone window's request, queued behind the read.
        owner.deliver();
        drop(release);

        assert_eq!(
            requestor.answer(&owner),
            after,
            "{} bytes: the window hears its own answer, not the gone one's",
            text.len()
        );
        let written = requestor
            .connection
            .get_property(false, requestor.window, gone, xproto::AtomEnum::ANY, 0, 1)
            .expect("the request is sent")
            .reply()
            .expect("the server answers");
        assert_eq!(
            written.type_,
            x11rb::NONE,
            "{} bytes: nothing is written for the gone window's request",
            text.len()
        );
        // A transfer hears the property's deletions too; an answer written
        // whole leaves nothing waiting on the window, which is let go.
        let (mask, what) = if incremental {
            (
                xproto::EventMask::PROPERTY_CHANGE | xproto::EventMask::STRUCTURE_NOTIFY,
                "a transfer hears the window's deletions and end",
            )
        } else {
            (
                xproto::EventMask::NO_EVENT,
                "a window nothing waits on is not heard",
            )
        };
        requestor.wait_until_heard_as(mask, what);
    }
}

/// Hold `owner`'s clipboard thread inside a command until the returned
/// sender drops: a read of the primary selection, which the thread answers
/// through a poster that waits for the case. The commands sent meanwhile are
/// carried out right after it, in the same batch, before the thread reads an
/// event. The completion is the read's, kept until the case ends.
fn hold_in_a_command(
    owner: &X11Clipboard,
) -> (std::sync::mpsc::Sender<()>, Completion<ClipboardRead>) {
    use super::command::{Command, Name, Owed, Reader};

    let (entered, held) = std::sync::mpsc::channel::<()>();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let released = CrossThreadMutex::new(released);
    let poster = OwnerPoster::new(move |_| {
        let _ = entered.send(());
        // A dropped sender lets go, as a send does.
        let _ = released.lock().recv_timeout(STEP);
        Err(OwnerRetired)
    });
    let source = CompletionSource::new(poster, PendingCompletions::new());
    let (read, answer) = source.pending::<ClipboardRead>();
    owner.send(Command::Read(
        Name::Primary,
        Reader::Text(Owed::new(answer)),
    ));
    held.recv_timeout(STEP)
        .expect("the thread answers the read");
    (release, read)
}

/// A requestor whose window goes after the owner thread's text for it
/// reached the clipboard's thread, but before the server took the thread's
/// next request, is never answered, though another window has its id by
/// then: the thread meets the server before it writes the answers it
/// decided, and the window's end it reads on the way drops the request,
/// whole or `INCR`. The requestor holds the server here, so the thread's
/// requests wait until the window went and another took its id; the server
/// is the case's own, so no other test's client waits with them.
#[test]
fn a_requestor_that_goes_before_its_answer_is_written_hears_nothing() {
    let Some(private) = PrivateServer::start() else {
        return;
    };
    let display = Some(private.display.as_str());
    for text in ["selected".to_owned(), "x".repeat(1 << 20)] {
        let owner = clipboard_on(&private.display);
        let asked = Rc::new(Cell::new(0));
        offer_primary_on(display, &owner, counted(&text, &asked));
        let requestor = Requestor::on(display, "PRIMARY");
        // Interned before the grab, which serves no other connection.
        let (gone, after) = (requestor.atom("FLUI_GONE"), requestor.atom("FLUI_AFTER"));
        requestor.send_request(gone);
        assert_eq!(
            requestor.heard(),
            Vec::<xproto::Atom>::new(),
            "the request waits on the owner thread"
        );

        let (release, _read) = hold_in_a_command(&owner);
        // The text for the gone window's request, decided behind the read.
        owner.deliver();
        requestor
            .connection
            .grab_server()
            .expect("the request is sent");
        requestor.round_trip();
        drop(release);
        // The thread goes on to the answers it decided, and waits on the
        // server for whatever it sends.
        std::thread::sleep(Duration::from_millis(50));
        requestor.replace_window();
        requestor.send_request(after);
        requestor
            .connection
            .ungrab_server()
            .expect("the request is sent");
        requestor.round_trip();

        assert_eq!(
            requestor.answer(&owner),
            after,
            "{} bytes: the window hears its own answer, not the gone one's",
            text.len()
        );
        let written = requestor
            .connection
            .get_property(false, requestor.window, gone, xproto::AtomEnum::ANY, 0, 1)
            .expect("the request is sent")
            .reply()
            .expect("the server answers");
        assert_eq!(
            written.type_,
            x11rb::NONE,
            "{} bytes: nothing is written for the gone window's request",
            text.len()
        );
    }
}

/// Every requestor the clipboard's thread owes an answer when it stops is
/// told, though `Stop` comes in the same batch as the owner thread's text:
/// text that fits one request is written; text that would go `INCR` is
/// refused, since the transfer would not outlive the connection, and nothing
/// of it is written; a request still waiting on the owner thread is refused,
/// since the owner is going.
#[test]
fn every_requestor_owed_an_answer_as_the_thread_stops_is_told() {
    use super::command::Command;

    let Some(_server) = server() else {
        return;
    };
    let incr = atom("INCR");
    let rows = [
        ("whole text decided", "selected".to_owned(), true, true),
        ("INCR text decided", "x".repeat(1 << 20), true, false),
        (
            "still waiting on the owner",
            "selected".to_owned(),
            false,
            false,
        ),
    ];
    for (case, text, delivered, written) in rows {
        let mut owner = clipboard();
        let asked = Rc::new(Cell::new(0));
        offer_primary(&owner, counted(&text, &asked));
        let requestor = Requestor::new();
        let property = atom("FLUI_BEFORE_STOP");
        requestor.send_request(property);
        assert_eq!(
            requestor.heard(),
            Vec::<xproto::Atom>::new(),
            "{case}: the request waits on the owner thread"
        );

        let (release, _read) = hold_in_a_command(&owner);
        if delivered {
            owner.deliver();
        }
        owner.send(Command::Stop);
        drop(release);
        owner
            .thread
            .take()
            .expect("the thread runs")
            .join()
            .expect("the thread ends without a panic");

        let expected = if written { property } else { x11rb::NONE };
        assert_eq!(requestor.answer(&owner), expected, "{case}: told");
        let kind = requestor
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
            .expect("the server answers")
            .type_;
        assert_ne!(kind, incr, "{case}: no transfer starts as the thread ends");
        if !written {
            assert_eq!(kind, x11rb::NONE, "{case}: nothing is written");
        }
    }
}

/// A panic in the clipboard's thread ends its loop, not the answers it
/// decided: here the delivery of a read's answer fails in the batch right
/// behind the owner thread's text, and the requestor still hears it.
#[test]
fn a_panic_in_the_thread_still_answers_what_it_decided() {
    use super::command::{Command, Name, Owed, Reader};

    let Some(_server) = server() else {
        return;
    };
    let mut owner = clipboard();
    let asked = Rc::new(Cell::new(0));
    offer_primary(&owner, counted("selected", &asked));
    let requestor = Requestor::new();
    let property = atom("FLUI_BEFORE_PANIC");
    requestor.send_request(property);
    assert_eq!(
        requestor.heard(),
        Vec::<xproto::Atom>::new(),
        "the request waits on the owner thread"
    );

    let (release, _read) = hold_in_a_command(&owner);
    owner.deliver();
    let failing = CompletionSource::new(
        OwnerPoster::new(|_| panic!("the owner's queue failed")),
        PendingCompletions::new(),
    );
    let (_failed, answer) = failing.pending::<ClipboardRead>();
    owner.send(Command::Read(
        Name::Primary,
        Reader::Text(Owed::new(answer)),
    ));
    drop(release);
    owner
        .thread
        .take()
        .expect("the thread runs")
        .join()
        .expect("the thread contains its panic");

    assert_eq!(
        requestor.answer(&owner),
        property,
        "the requestor hears the answer decided before the panic"
    );
}

/// The clipboard's thread ends in time though another client holds the
/// server, which then reads none of its requests, and sends the clipboard's
/// window an event every half second meanwhile: dropping the clipboard, as
/// an application exits, waits on the server no longer than the close's
/// bound when the thread was idle (twice that when the clipboard holds a
/// text, which the margin covers), and one wait's bound more when it waited
/// on a reply (a request heard before the grab, whose requestor it checks)
/// or on room to write (text larger than a socket's buffer, written whole).
/// The events arriving meanwhile do not move a wait's deadline. The server
/// is the case's own, so no other test's client waits on the grab.
#[test]
fn the_thread_ends_in_time_while_another_client_holds_the_server() {
    use super::connection::REPLY_TIMEOUT;

    #[derive(Debug, Clone, Copy)]
    enum Held {
        /// The thread waits on nothing as the grab starts.
        Idle,
        /// The thread waits on the server's reply as the grab starts.
        MidReply,
        /// The thread waits to write as the grab starts.
        MidWrite,
    }

    let Some(private) = PrivateServer::start() else {
        return;
    };
    let display = Some(private.display.as_str());
    let margin = Duration::from_secs(1);
    let rows = [
        // The close's 300 ms, and the margin.
        (Held::Idle, Duration::from_millis(300) + margin),
        (Held::MidReply, REPLY_TIMEOUT + margin),
        (Held::MidWrite, REPLY_TIMEOUT + margin),
    ];
    for (held, bound) in rows {
        let owner = clipboard_on(&private.display);
        let asked = Rc::new(Cell::new(0));
        offer_primary_on(display, &owner, counted("selected", &asked));
        // Whole, but past what a socket's buffer holds.
        let large = "x".repeat(250_000);
        write_unobserved(&owner, ClipboardWrite::text(large.clone()));
        assert_eq!(Answers::new().read(&owner).as_deref(), Some(large.as_str()));
        let selection = if matches!(held, Held::MidWrite) {
            "CLIPBOARD"
        } else {
            "PRIMARY"
        };
        let requestor = Requestor::on(display, selection);
        let property = requestor.atom("FLUI_BEFORE_THE_GRAB");
        let (holder, _) = RustConnection::connect(display).expect("the X server answers");
        let owners_window = holder
            .get_selection_owner(xproto::Atom::from(xproto::AtomEnum::PRIMARY))
            .expect("the request is sent")
            .reply()
            .expect("the server answers")
            .owner;
        let hold = || {
            holder.grab_server().expect("the request is sent");
            holder
                .get_input_focus()
                .expect("the request is sent")
                .reply()
                .expect("the server answers");
        };
        match held {
            Held::Idle => hold(),
            Held::MidReply | Held::MidWrite => {
                // The request reaches the thread while it is held in a
                // command, and the server is held before the thread checks
                // the request's window or writes its answer.
                let (release, _read) = hold_in_a_command(&owner);
                requestor.send_request(property);
                requestor.round_trip();
                hold();
                drop(release);
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        // Holds the server, sending the clipboard's window an event every
        // half second, until the case is done, or `STEP` has passed if the
        // clipboard never lets the case go on.
        let (done, waiting) = std::sync::mpsc::channel::<()>();
        let holding = std::thread::spawn(move || {
            let until = Instant::now() + STEP;
            while Instant::now() < until {
                match waiting.recv_timeout(Duration::from_millis(500)) {
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        let event = xproto::ClientMessageEvent::new(
                            32,
                            owners_window,
                            xproto::AtomEnum::STRING,
                            [0_u32; 5],
                        );
                        let _ = holder.send_event(
                            false,
                            owners_window,
                            xproto::EventMask::NO_EVENT,
                            event,
                        );
                        let _ = holder.flush();
                    }
                    _ => break,
                }
            }
            let _ = holder.ungrab_server();
            let _ = holder.flush();
        });

        let started = Instant::now();
        drop(owner);
        let ended = started.elapsed();
        drop(done);
        holding.join().expect("the holder lets the server go");
        assert!(
            ended < bound,
            "{held:?}: the clipboard ended after {ended:?}, past {bound:?}, waiting on a held server"
        );
    }
}

/// A write breaks the clipboard's connection only once it sends nothing for
/// [`REPLY_TIMEOUT`](super::connection::REPLY_TIMEOUT): one larger than a
/// socket's buffer, after a quiet spell longer than that since the step's
/// first request, goes out whole, while one to a server another client holds
/// breaks the connection by then. (That events arriving meanwhile do not
/// keep it going is the stream's own test.) The server is the case's own.
#[test]
fn a_write_breaks_the_connection_only_when_it_sends_nothing() {
    use super::connection::{REPLY_TIMEOUT, Replied, connect, reply_within};
    use x11rb::wrapper::ConnectionExt as _;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Server {
        /// Nobody holds it; the write comes past a reply's time after the
        /// step's first request.
        Quiet,
        /// Another client holds it as the write starts.
        Held,
    }

    let Some(private) = PrivateServer::start() else {
        return;
    };
    let display = Some(private.display.as_str());
    let margin = Duration::from_secs(1);
    // Whole, but past what a socket's buffer holds.
    let large = vec![b'x'; 250_000];
    for server in [Server::Quiet, Server::Held] {
        let (connection, screen) = connect(display).expect("the X server answers");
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
        connection.stream().bound_waits();
        connection.stream().begin_step();
        // The step's first request, a small one.
        let sync = connection.get_input_focus().expect("the request is sent");
        assert!(
            matches!(
                reply_within(&connection, sync).expect("the connection holds"),
                Replied::Reply(_)
            ),
            "{server:?}: the server answers before the write"
        );
        let (holder, _) = RustConnection::connect(display).expect("the X server answers");
        let (done, waiting) = std::sync::mpsc::channel::<()>();
        let holding = if server == Server::Quiet {
            std::thread::sleep(REPLY_TIMEOUT + Duration::from_millis(100));
            None
        } else {
            holder.grab_server().expect("the request is sent");
            holder
                .get_input_focus()
                .expect("the request is sent")
                .reply()
                .expect("the server answers");
            // Holds the server until the case is done, or `STEP` has passed
            // if the write never ends.
            Some(std::thread::spawn(move || {
                let _ = waiting.recv_timeout(STEP);
                let _ = holder.ungrab_server();
                let _ = holder.flush();
            }))
        };

        let started = Instant::now();
        let written = connection
            .change_property8(
                xproto::PropMode::REPLACE,
                window,
                xproto::AtomEnum::STRING,
                xproto::AtomEnum::STRING,
                &large,
            )
            .and_then(|_| connection.flush());
        let took = started.elapsed();
        drop(done);
        if let Some(holding) = holding {
            holding.join().expect("the holder lets the server go");
        }
        if server == Server::Quiet {
            written.expect("the write goes out");
            let cookie = connection
                .get_property(
                    false,
                    window,
                    xproto::AtomEnum::STRING,
                    xproto::AtomEnum::STRING,
                    0,
                    u32::MAX,
                )
                .expect("the request is sent");
            let Replied::Reply(reply) =
                reply_within(&connection, cookie).expect("the connection holds")
            else {
                panic!("the server answers");
            };
            assert_eq!(reply.value.len(), large.len(), "the write went out whole");
        } else {
            assert!(
                written.is_err(),
                "{server:?}: a write to a held server breaks the connection"
            );
            assert!(
                took < REPLY_TIMEOUT + margin,
                "{server:?}: the write broke after {took:?}, past {:?}",
                REPLY_TIMEOUT + margin
            );
        }
    }
}

/// Commands queued behind a held server cost it one reply's wait at most: a
/// reply that comes too late leaves the server counted as held in the
/// thread's step until it shows it answers again, so the reads queued with
/// it answer at once; and
/// with `Stop` among them none waits at all, the clipboard ending within the
/// close's bound. The server is the case's own.
#[test]
fn commands_queued_behind_a_held_server_wait_once_at_most() {
    use super::command::{Command, Name, Owed, Reader};
    use super::connection::REPLY_TIMEOUT;

    let Some(private) = PrivateServer::start() else {
        return;
    };
    let display = Some(private.display.as_str());
    let margin = Duration::from_secs(1);
    let rows = [
        ("three reads", false, REPLY_TIMEOUT + margin),
        (
            "three reads and Stop",
            true,
            Duration::from_millis(300) + margin,
        ),
    ];
    for (case, stops, bound) in rows {
        let mut owner = clipboard_on(&private.display);
        let asked = Rc::new(Cell::new(0));
        offer_primary_on(display, &owner, counted("selected", &asked));
        let (holder, _) = RustConnection::connect(display).expect("the X server answers");
        let settling = crate::testing::clipboard::SettlingOwner::new();

        // Each read asks the server whether the clipboard still owns the
        // selection; all of them, and `Stop`, reach the thread in one batch.
        let (release, _read) = hold_in_a_command(&owner);
        holder.grab_server().expect("the request is sent");
        holder
            .get_input_focus()
            .expect("the request is sent")
            .reply()
            .expect("the server answers");
        let mut reads: Vec<Completion<ClipboardRead>> = (0..3)
            .map(|_| {
                let (read, answer) = settling.pending::<ClipboardRead>();
                owner.send(Command::Read(
                    Name::Primary,
                    Reader::Text(Owed::new(answer)),
                ));
                read
            })
            .collect();
        if stops {
            owner.send(Command::Stop);
        }
        let started = Instant::now();
        drop(release);
        if stops {
            owner
                .thread
                .take()
                .expect("the thread runs")
                .join()
                .expect("the thread ends without a panic");
        } else {
            for read in &mut reads {
                settling
                    .settle_within(read, 4 * STEP)
                    .expect("the read is answered in time")
                    .expect("the read is answered, not abandoned")
                    .expect("the read answers");
            }
        }
        let ended = started.elapsed();
        holder.ungrab_server().expect("the request is sent");
        holder.flush().expect("the request is sent");
        assert!(
            ended < bound,
            "{case}: done after {ended:?}, past {bound:?}"
        );
    }
}

/// A requestor's window the thread selected on while the server was held,
/// which did not answer in time, ends up selected as what waits on it
/// needs: nothing, its request refused, whatever the server carries out once
/// it answers again. The server is the case's own.
#[test]
fn a_selection_the_server_answers_late_ends_as_the_window_needs() {
    use super::connection::REPLY_TIMEOUT;

    let Some(private) = PrivateServer::start() else {
        return;
    };
    let display = Some(private.display.as_str());
    let owner = clipboard_on(&private.display);
    let asked = Rc::new(Cell::new(0));
    offer_primary_on(display, &owner, counted("selected", &asked));
    let requestor = Requestor::on(display, "PRIMARY");
    let property = requestor.atom("FLUI_LATE_SELECTION");
    let (holder, _) = RustConnection::connect(display).expect("the X server answers");

    // The request reaches the thread while it is held in a command, and the
    // server is held before the thread selects on the request's window.
    let (release, _read) = hold_in_a_command(&owner);
    requestor.send_request(property);
    requestor.round_trip();
    holder.grab_server().expect("the request is sent");
    holder
        .get_input_focus()
        .expect("the request is sent")
        .reply()
        .expect("the server answers");
    drop(release);
    std::thread::sleep(REPLY_TIMEOUT + Duration::from_millis(500));
    holder.ungrab_server().expect("the request is sent");
    holder.flush().expect("the request is sent");

    assert_eq!(
        requestor.answer(&owner),
        x11rb::NONE,
        "the request is refused"
    );
    requestor.wait_until_heard_as(
        xproto::EventMask::NO_EVENT,
        "the window nothing waits on is not heard",
    );
}

/// Clients that flood the clipboard's thread with requests do not hold up
/// an answer the owner thread sends meanwhile: it is written once the events
/// ahead of its mark are handled, while the flood behind it goes on. The
/// server is the case's own: the flood saturates the server it runs on, and
/// on the run's shared display it would slow every other test's client.
#[test]
fn a_flood_of_requests_does_not_hold_up_a_decided_answer() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let Some(private) = PrivateServer::start() else {
        return;
    };
    let display = private.display.clone();
    let owner = clipboard_on(&display);
    let asked = Rc::new(Cell::new(0));
    offer_primary_on(Some(&display), &owner, counted("selected", &asked));
    let requestor = Requestor::on(Some(&display), "PRIMARY");
    let property = requestor.atom("FLUI_IN_THE_FLOOD");
    requestor.send_request(property);
    assert_eq!(
        requestor.heard(),
        Vec::<xproto::Atom>::new(),
        "the request waits on the owner thread"
    );

    let flooding = Arc::new(AtomicBool::new(true));
    let flooders: Vec<std::thread::JoinHandle<()>> = (0..4)
        .map(|_| {
            let flooding = Arc::clone(&flooding);
            let display = display.clone();
            std::thread::spawn(move || {
                let flooder = Requestor::on(Some(&display), "PRIMARY");
                let target = flooder.atom("FLUI_FLOOD");
                let primary = xproto::Atom::from(xproto::AtomEnum::PRIMARY);
                while flooding.load(Ordering::Relaxed) {
                    for _ in 0..256 {
                        flooder
                            .connection
                            .convert_selection(
                                flooder.window,
                                primary,
                                flooder.targets,
                                target,
                                x11rb::CURRENT_TIME,
                            )
                            .expect("the request is sent");
                    }
                    flooder.connection.flush().expect("the request is sent");
                    while let Ok(Some(_)) = flooder.connection.poll_for_event() {}
                }
            })
        })
        .collect();
    // The flood under way before the owner thread's text reaches the thread.
    std::thread::sleep(Duration::from_millis(50));

    // The flood stops whether or not the answer came, so no later case
    // runs in it.
    let mut failure = flui_foundation::panic::FirstPanic::new();
    // The answer waits for the events ahead of its mark, which a flood piles
    // up faster than the thread handles them: seconds here, never while the
    // flood lasts when a step's drain has no bound.
    let answered = failure.contain(|| requestor.answer_within(&owner, 3 * STEP));
    flooding.store(false, Ordering::Relaxed);
    for flooder in flooders {
        flooder.join().expect("the flooder ends");
    }
    failure.resume();
    assert_eq!(
        answered,
        Some(property),
        "the answer is written during the flood"
    );
}

/// Ask the `CLIPBOARD` selection's owner for `target` as another client
/// would, and answer what it wrote: its type and bytes, or `None` when it
/// refused.
fn convert(target: &[u8]) -> Option<(xproto::Atom, Vec<u8>)> {
    let (requestor, screen) = RustConnection::connect(None).expect("the X server answers");
    let root = requestor.setup().roots[screen].root;
    let window = requestor.generate_id().expect("an id");
    requestor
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
    let atom = |name: &[u8]| {
        requestor
            .intern_atom(false, name)
            .expect("the request is sent")
            .reply()
            .expect("the server answers")
            .atom
    };
    let (clipboard, target, property) = (atom(b"CLIPBOARD"), atom(target), atom(b"FLUI_TEST"));
    requestor
        .convert_selection(window, clipboard, target, property, x11rb::CURRENT_TIME)
        .expect("the request is sent");
    requestor.flush().expect("the request is sent");
    let deadline = Instant::now() + STEP;
    let answered = loop {
        match requestor.poll_for_event().expect("the connection holds") {
            Some(x11rb::protocol::Event::SelectionNotify(notify)) => {
                break notify.property != x11rb::NONE;
            }
            Some(_) => {}
            None => {
                assert!(Instant::now() < deadline, "the owner never answered");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    };
    if !answered {
        return None;
    }
    let reply = requestor
        .get_property(true, window, property, xproto::AtomEnum::ANY, 0, 1 << 16)
        .expect("the request is sent")
        .reply()
        .expect("the server answers");
    Some((reply.type_, reply.value))
}

/// The atoms of a `TARGETS` answer.
fn targets() -> Vec<xproto::Atom> {
    let (_, bytes) = convert(b"TARGETS").expect("the owner answers TARGETS");
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|atom| u32::from_ne_bytes(*atom))
        .collect::<Vec<xproto::Atom>>()
}

/// The atom `name` names on the run's server.
fn atom(name: &str) -> xproto::Atom {
    let (connection, _) = RustConnection::connect(None).expect("the X server answers");
    intern_on(&connection, name)
}

/// The atom `name` names on `connection`'s server.
fn intern_on(connection: &RustConnection, name: &str) -> xproto::Atom {
    connection
        .intern_atom(false, name.as_bytes())
        .expect("the request is sent")
        .reply()
        .expect("the server answers")
        .atom
}

/// A concealed write pastes back, and the selection offers KDE's
/// password-manager hint beside its text, which a clipboard manager reads as
/// "keep it out of the history"; an ordinary write after it offers none.
#[test]
fn a_concealed_write_offers_the_password_manager_hint() {
    let Some(_server) = server() else {
        return;
    };
    let answers = Answers::new();
    let clipboard = clipboard();
    let hint = atom(CONCEALED_HINT);
    assert_eq!(
        a_concealed_write_stays_out_of_history(&clipboard, |clipboard| answers.read(clipboard)),
        Ok(())
    );
    assert!(targets().contains(&hint), "TARGETS offers the hint");
    assert_eq!(
        convert(CONCEALED_HINT.as_bytes()),
        Some((hint, CONCEALED_HINT_VALUE.to_vec()))
    );

    write_unobserved(&clipboard, ClipboardWrite::text("plain".to_owned()));
    assert_eq!(answers.read(&clipboard).as_deref(), Some("plain"));
    assert!(
        !targets().contains(&hint),
        "an ordinary write offers no hint"
    );
    assert_eq!(convert(CONCEALED_HINT.as_bytes()), None);
}

/// When the thread ends, here because the owner's queue fails as a read is
/// answered, its connection closes and the selections it owned with it: the
/// application's offer is not the selection any more, and the owner's turn
/// drops its closure.
#[test]
fn an_offer_ends_with_its_thread() {
    let Some(_server) = server() else {
        return;
    };
    let owner = clipboard();
    let asked = Rc::new(Cell::new(0));
    let text = counted("selected", &asked);
    let held = Rc::downgrade(&text);
    offer_primary(&owner, text);
    assert!(owner.owns(), "the offer is the selection");

    write_unobserved(&owner, ClipboardWrite::text("copied".to_owned()));
    let poster = OwnerPoster::new(|_| panic!("the owner's queue failed"));
    let source = CompletionSource::new(poster, PendingCompletions::new());
    let (_read, answer) = source.pending::<ClipboardRead>();
    NativeClipboard::read_text(&owner, answer);
    let deadline = Instant::now() + STEP;
    while owner.owns() {
        assert!(
            Instant::now() < deadline,
            "the offer outlived the thread that owned it"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    owner.deliver();
    assert!(held.upgrade().is_none(), "the turn dropped the closure");
    assert_eq!(asked.get(), 0);
}

/// What a client that owns `CLIPBOARD` writes for one target it is asked.
#[derive(Clone)]
enum Written {
    /// Bytes, typed as the atom this names.
    Bytes(&'static str, &'static [u8]),
    /// 32-bit words, typed as the atom this names.
    Words(&'static str, &'static [u32]),
    /// The atoms these name, as `TARGETS` is answered.
    Atoms(&'static [&'static str]),
}

/// A client that owns `CLIPBOARD` and answers each target it is asked with
/// what stands beside it, refusing every other, until it is dropped.
struct AnsweringOwner {
    stop: Arc<std::sync::atomic::AtomicBool>,
    /// The targets asked for so far.
    asked: Arc<CrossThreadMutex<Vec<xproto::Atom>>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl AnsweringOwner {
    fn start(answers: &[(&'static str, Written)]) -> Self {
        use std::sync::atomic::Ordering;
        use x11rb::wrapper::ConnectionExt as _;

        let owner = silent_owner();
        let answers: Vec<(xproto::Atom, xproto::Atom, Written)> = answers
            .iter()
            .map(|(target, written)| {
                let written = match written {
                    Written::Atoms(names) => {
                        let atoms: Vec<xproto::Atom> =
                            names.iter().map(|name| atom(name)).collect();
                        Written::Words("ATOM", atoms.leak())
                    }
                    Written::Bytes(..) | Written::Words(..) => written.clone(),
                };
                let kind = match &written {
                    Written::Bytes(kind, _) | Written::Words(kind, _) => kind,
                    Written::Atoms(_) => unreachable!("BUG: atoms are words by now"),
                };
                (atom(target), atom(kind), written)
            })
            .collect();
        let asked = Arc::new(CrossThreadMutex::new(Vec::new()));
        let asks = Arc::clone(&asked);
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let thread = std::thread::spawn(move || {
            while !stopped.load(Ordering::Acquire) {
                let Some(x11rb::protocol::Event::SelectionRequest(request)) =
                    owner.poll_for_event().expect("the connection holds")
                else {
                    std::thread::sleep(Duration::from_millis(2));
                    continue;
                };
                asks.lock().push(request.target);
                let written = answers
                    .iter()
                    .find(|(target, _, _)| *target == request.target);
                let (requestor, property) = (request.requestor, request.property);
                let property = match written {
                    Some((_, kind, Written::Bytes(_, bytes))) => owner
                        .change_property8(
                            xproto::PropMode::REPLACE,
                            requestor,
                            property,
                            *kind,
                            bytes,
                        )
                        .map(|_| property),
                    Some((_, kind, Written::Words(_, words))) => owner
                        .change_property32(
                            xproto::PropMode::REPLACE,
                            requestor,
                            property,
                            *kind,
                            words,
                        )
                        .map(|_| property),
                    Some((_, _, Written::Atoms(_))) | None => Ok(x11rb::NONE),
                }
                .expect("the request is sent");
                notify(&owner, &request, property);
                if let Some((_, _, Written::Words("INCR", _))) = written {
                    end_transfer(&owner, &request, &stopped);
                }
            }
        });
        Self {
            stop,
            asked,
            thread: Some(thread),
        }
    }
}

/// Tell the client that made `request` that it is answered in `property`.
fn notify(owner: &RustConnection, request: &xproto::SelectionRequestEvent, property: xproto::Atom) {
    let event = xproto::SelectionNotifyEvent {
        response_type: xproto::SELECTION_NOTIFY_EVENT,
        sequence: 0,
        time: request.time,
        requestor: request.requestor,
        selection: request.selection,
        target: request.target,
        property,
    };
    owner
        .send_event(false, request.requestor, xproto::EventMask::NO_EVENT, event)
        .expect("the request is sent");
    owner.flush().expect("the request is sent");
}

/// Once the client that made `request` took the `INCR` header, tell it once
/// more, as no owner should, that it has none, and write the zero-length
/// chunk that ends the transfer.
fn end_transfer(
    owner: &RustConnection,
    request: &xproto::SelectionRequestEvent,
    stopped: &std::sync::atomic::AtomicBool,
) {
    use x11rb::wrapper::ConnectionExt as _;
    let (requestor, property) = (request.requestor, request.property);
    while !stopped.load(std::sync::atomic::Ordering::Acquire) {
        let header = owner
            .get_property(false, requestor, property, xproto::AtomEnum::ANY, 0, 0)
            .expect("the request is sent")
            .reply()
            .expect("the server answers");
        if header.type_ == x11rb::NONE {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    notify(owner, request, x11rb::NONE);
    owner
        .change_property8(
            xproto::PropMode::REPLACE,
            requestor,
            property,
            xproto::AtomEnum::ATOM,
            &[],
        )
        .expect("the request is sent");
    owner.flush().expect("the request is sent");
}

impl Drop for AnsweringOwner {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// An owner answers a form with bytes typed as that form. An answer of
/// another type or width is not the text asked for, whatever its bytes
/// decode to: the read passes it over and asks the next form, and reads as
/// nothing once no form was answered with text.
#[test]
fn an_answer_that_is_not_the_form_asked_for_is_passed_over() {
    use Written::{Bytes, Words};

    const UTF8: &str = "UTF8_STRING";
    const PLAIN: &str = "text/plain;charset=utf-8";
    const LATIN1: &str = "STRING";
    // Words whose bytes read as text in either byte order.
    const WORDS: &[u32] = &[0x4443_4241, 0x4847_4645];
    /// A case, what the owner writes for each target, what the read answers.
    type Row = (
        &'static str,
        &'static [(&'static str, Written)],
        Option<&'static str>,
    );

    let Some(_server) = server() else {
        return;
    };
    let table: [Row; 5] = [
        (
            "the form asked for",
            &[(UTF8, Bytes(UTF8, b"text"))],
            Some("text"),
        ),
        (
            "words where bytes were asked for",
            &[(UTF8, Words(UTF8, WORDS)), (PLAIN, Bytes(PLAIN, b"plain"))],
            Some("plain"),
        ),
        (
            "a list of atoms",
            &[
                (UTF8, Words("ATOM", WORDS)),
                (LATIN1, Bytes(LATIN1, b"\xe9t\xe9")),
            ],
            Some("\u{e9}t\u{e9}"),
        ),
        (
            "bytes typed as another form",
            &[
                (UTF8, Bytes(LATIN1, b"\xe9t\xe9")),
                (PLAIN, Bytes(PLAIN, b"plain")),
            ],
            Some("plain"),
        ),
        (
            "no form answered with text",
            &[
                (UTF8, Words("ATOM", WORDS)),
                (PLAIN, Bytes("INTEGER", b"1234")),
                (LATIN1, Words(LATIN1, WORDS)),
            ],
            None,
        ),
    ];
    for (case, written, expected) in table {
        let _owner = AnsweringOwner::start(written);
        let answers = Answers::new();
        let reader = clipboard();
        assert_eq!(answers.read(&reader).as_deref(), expected, "{case}");
    }
}

/// A write answers once the clipboard's thread owns the selection with it,
/// and a write that a newer one replaced before it owned shares the newer
/// one's answer: no write is left unanswered (ADR-0337).
#[test]
fn a_clipboard_write_answers_once_it_owns_the_selection() {
    let Some(_server) = server() else {
        return;
    };
    let clipboard = clipboard();
    let owner = crate::testing::clipboard::SettlingOwner::new();
    let (mut first, answer) = owner.pending::<flui_platform::ClipboardWritten>();
    NativeClipboard::write(&clipboard, ClipboardWrite::text("replaced"), answer);
    let (mut second, answer) = owner.pending::<flui_platform::ClipboardWritten>();
    NativeClipboard::write(&clipboard, ClipboardWrite::text("owned"), answer);
    for written in [&mut first, &mut second] {
        assert_eq!(
            owner
                .settle_within(written, STEP)
                .expect("the write is answered in time")
                .expect("the write is answered, not abandoned"),
            Ok(())
        );
    }
    assert_eq!(Answers::new().read(&clipboard).as_deref(), Some("owned"));
}

/// A clipboard whose thread has ended answers every write and read
/// `Gone`, never leaving one without a typed answer: retrying cannot
/// succeed.
#[test]
fn a_clipboard_whose_thread_ended_answers_gone() {
    let Some(_server) = server() else {
        return;
    };
    let mut clipboard = clipboard();
    clipboard.send(super::command::Command::Stop);
    clipboard
        .thread
        .take()
        .expect("the thread runs")
        .join()
        .expect("the thread ends without a panic");
    let owner = crate::testing::clipboard::SettlingOwner::new();
    let (mut written, answer) = owner.pending::<flui_platform::ClipboardWritten>();
    NativeClipboard::write(&clipboard, ClipboardWrite::text("late"), answer);
    assert_eq!(
        owner
            .settle_within(&mut written, STEP)
            .expect("the write is answered in time")
            .expect("the write is answered, not abandoned"),
        Err(ClipboardError::Gone)
    );
    let (mut read, answer) = owner.pending::<ClipboardRead>();
    NativeClipboard::read_text(&clipboard, answer);
    assert_eq!(
        owner
            .settle_within(&mut read, STEP)
            .expect("the read is answered in time")
            .expect("the read is answered, not abandoned"),
        Err(ClipboardError::Gone)
    );
}

/// A read or write command that drops without the thread taking it (sent
/// as the thread ends, after its last drain) answers `Gone`.
#[test]
fn a_command_dropped_untaken_answers_gone() {
    use super::command::{Command, Owed, Reader};
    let owner = crate::testing::clipboard::SettlingOwner::new();
    let (mut written, answer) = owner.pending::<flui_platform::ClipboardWritten>();
    drop(Command::Write(
        ClipboardWrite::text("late"),
        Owed::new(answer),
    ));
    let (mut read, answer) = owner.pending::<ClipboardRead>();
    drop(Command::Read(
        super::command::Name::Clipboard,
        Reader::Text(Owed::new(answer)),
    ));
    for (what, answer) in [
        (
            "write",
            owner
                .settle_within(&mut written, STEP)
                .expect("answered in time")
                .expect("answered, not abandoned"),
        ),
        (
            "read",
            owner
                .settle_within(&mut read, STEP)
                .expect("answered in time")
                .expect("answered, not abandoned")
                .map(|_| ()),
        ),
    ] {
        assert_eq!(answer, Err(ClipboardError::Gone), "{what}");
    }
    // A conditional clear dropped untaken answers `Gone` the same way.
    let (mut cleared, answer) = owner.pending::<ExpiredClear>();
    drop(Command::ClearExpired(
        ExpiredEntry::Any,
        super::command::OwedClear::new(answer),
    ));
    assert_eq!(
        owner
            .settle_within(&mut cleared, STEP)
            .expect("answered in time")
            .expect("answered, not abandoned"),
        ExpiredClear::Failed(ClipboardError::Gone)
    );
}

/// Ask `clipboard` to clear `entry` if it still holds it, and wait for the
/// answer.
fn clear(answers: &Answers, clipboard: &X11Clipboard, entry: ExpiredEntry) -> ExpiredClear {
    let (mut completion, resolver) = answers.source.pending::<ExpiredClear>();
    clipboard.clear_expired(entry, resolver);
    let deadline = Instant::now() + STEP;
    loop {
        let jobs = std::mem::take(&mut *answers.queue.lock());
        let scope = OwnerScope::new(&answers.pending);
        for job in jobs {
            job.run(&scope);
        }
        if let Some(outcome) = completion.poll() {
            return outcome.expect("the clear is answered, not abandoned");
        }
        assert!(Instant::now() < deadline, "timed out waiting for the clear");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn expiring(text: &str) -> ClipboardWrite {
    ClipboardWrite::text(text).expires_after(
        ClipboardExpiry::try_new(Duration::from_secs(30)).expect("thirty seconds expire"),
    )
}

/// An expiring entry is given up while the clipboard still holds it, and a
/// client that reads finds nothing; a copy another client made after it is
/// left alone; a clear asked right behind its write waits for the write to
/// own the selection (ADR-0363).
#[test]
fn an_expiring_entry_is_given_up_only_while_the_clipboard_still_holds_it() {
    let Some(_server) = server() else {
        return;
    };
    let answers = Answers::new();
    let first = clipboard();
    let second = clipboard();

    // A read through the writer waits for its write to own the selection, so
    // the other client reads only once the server has it.
    let write = expiring("secret");
    let entry = write.entry().expect("an expiring write");
    write_unobserved(&first, write);
    assert_eq!(answers.read(&first).as_deref(), Some("secret"));
    assert_eq!(answers.read(&second).as_deref(), Some("secret"));
    assert_eq!(
        clear(&answers, &first, ExpiredEntry::Entry(entry)),
        ExpiredClear::Cleared
    );
    assert_eq!(answers.read(&second), None, "the entry is gone");

    let write = expiring("secret");
    let entry = write.entry().expect("an expiring write");
    write_unobserved(&first, write);
    assert_eq!(answers.read(&first).as_deref(), Some("secret"));
    assert_eq!(answers.read(&second).as_deref(), Some("secret"));
    write_unobserved(&second, ClipboardWrite::text("theirs".to_owned()));
    assert_eq!(answers.read(&second).as_deref(), Some("theirs"));
    assert_eq!(
        clear(&answers, &first, ExpiredEntry::Entry(entry)),
        ExpiredClear::NotHeld
    );
    assert_eq!(
        answers.read(&first).as_deref(),
        Some("theirs"),
        "the later copy survives"
    );

    let write = expiring("secret");
    let entry = write.entry().expect("an expiring write");
    write_unobserved(&first, write);
    assert_eq!(
        clear(&answers, &first, ExpiredEntry::Entry(entry)),
        ExpiredClear::Cleared,
        "the clear waited for the write behind it"
    );
    assert_eq!(answers.read(&second), None);
}

/// The clipboard owns `text`, and its primary selection is offered, which
/// [`hold_in_a_command`] needs; it returns once the clipboard owns the text.
fn own_text_and_offer(owner: &X11Clipboard, text: String) {
    let asked = Rc::new(Cell::new(0));
    offer_primary(owner, counted("selected", &asked));
    write_unobserved(owner, ClipboardWrite::text(text.clone()));
    // A read after a write answers once the write owns the clipboard.
    assert_eq!(Answers::new().read(owner).as_deref(), Some(text.as_str()));
}

/// A requestor whose window went before its `INCR` transfer started holds
/// no writer: the thread checks that the server lets it hear the window's
/// property deletions before the transfer is decided, and a window that is
/// gone is never answered, so every one of [`MAX_TRANSFERS`] transfers starts
/// for the next requestor at once.
///
/// [`MAX_TRANSFERS`]: crate::host::MAX_TRANSFERS
#[test]
fn a_requestor_gone_before_its_transfer_starts_holds_no_writer() {
    let Some(_server) = server() else {
        return;
    };
    let owner = clipboard();
    own_text_and_offer(&owner, "x".repeat(1 << 20));
    let gone = Requestor::on(None, "CLIPBOARD");
    let property = gone.atom("FLUI_GONE");

    // The request reaches the thread while it is held, from a window
    // destroyed before the thread hears it.
    let (release, _read) = hold_in_a_command(&owner);
    gone.send_request(property);
    gone.round_trip();
    gone.connection
        .destroy_window(gone.window)
        .expect("the request is sent");
    gone.round_trip();
    drop(release);

    let next = Requestor::on(None, "CLIPBOARD");
    next.hold_every_writer(&owner);
}

/// A request whose requestor is the clipboard thread's own window is
/// refused: no client writes the thread's properties, its marks among them,
/// through a conversion.
#[test]
fn a_request_into_the_clipboard_threads_own_window_is_refused() {
    let Some(_server) = server() else {
        return;
    };
    let owner = clipboard();
    own_text_and_offer(&owner, "owned".to_owned());
    let foreign = Requestor::on(None, "CLIPBOARD");
    let owners_window = foreign
        .connection
        .get_selection_owner(foreign.selection)
        .expect("the request is sent")
        .reply()
        .expect("the server answers")
        .owner;
    let property = foreign.atom("FLUI_FOREIGN");
    foreign
        .connection
        .convert_selection(
            owners_window,
            foreign.selection,
            foreign.targets,
            property,
            x11rb::CURRENT_TIME,
        )
        .expect("the request is sent");
    // The thread hears requests in order: once the requestor's own is
    // answered, the foreign one was heard.
    assert_eq!(foreign.heard(), Vec::<xproto::Atom>::new());
    let written = foreign
        .connection
        .get_property(false, owners_window, property, xproto::AtomEnum::ANY, 0, 1)
        .expect("the request is sent")
        .reply()
        .expect("the server answers")
        .type_;
    assert_eq!(written, x11rb::NONE, "nothing is written into its window");
}

/// With no clipboard manager to keep it, a write in the batch of commands
/// that stops the clipboard's thread owns no selection: the clipboard is
/// ending, its connection closes a moment later, and the write answers `Gone`
/// instead of taking the selection for that moment. The case's own server,
/// where no manager runs.
#[test]
fn a_write_in_the_batch_that_stops_the_thread_owns_nothing() {
    use super::command::Command;

    let Some(private) = PrivateServer::start() else {
        return;
    };
    let mut owner = clipboard_on(&private.display);
    let asked = Rc::new(Cell::new(0));
    offer_primary_on(Some(&private.display), &owner, counted("selected", &asked));
    let settling = crate::testing::clipboard::SettlingOwner::new();

    let (release, _read) = hold_in_a_command(&owner);
    let (mut written, answer) = settling.pending::<flui_platform::ClipboardWritten>();
    NativeClipboard::write(&owner, ClipboardWrite::text("late"), answer);
    owner.send(Command::Stop);
    drop(release);
    owner
        .thread
        .take()
        .expect("the thread runs")
        .join()
        .expect("the thread ends without a panic");

    assert_eq!(
        settling
            .settle_within(&mut written, STEP)
            .expect("the write is answered in time")
            .expect("the write is answered, not abandoned"),
        Err(ClipboardError::Gone)
    );
}
