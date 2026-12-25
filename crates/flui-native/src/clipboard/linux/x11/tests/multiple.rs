//! A `MULTIPLE` request asks for several targets at once, each into a
//! property of its own (ICCCM §2.6.2): session clipboard managers read a copy
//! that way.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use flui_platform::ClipboardWrite;
use x11rb::NONE;
use x11rb::connection::Connection as _;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{self, AtomEnum, ConnectionExt as _, PropMode};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use super::hand_over::copy;
use super::{Requestor, STEP, clipboard, counted, intern_on, offer_primary, server};
use crate::host::MAX_CHUNK;
use crate::owner::linux::x11::LoopClipboard as _;

/// The type and bytes of a requestor's property, taken from it.
type Taken = (xproto::Atom, Vec<u8>);

/// A requestor of several targets in one request, on a window that hears its
/// own properties change.
pub(super) struct ReadsMany<'a> {
    connection: &'a RustConnection,
    window: xproto::Window,
    selection: xproto::Atom,
    multiple: xproto::Atom,
    incr: xproto::Atom,
}

impl<'a> ReadsMany<'a> {
    pub(super) fn of(
        connection: &'a RustConnection,
        window: xproto::Window,
        selection: xproto::Atom,
    ) -> Self {
        connection
            .change_window_attributes(
                window,
                &xproto::ChangeWindowAttributesAux::new()
                    .event_mask(xproto::EventMask::PROPERTY_CHANGE),
            )
            .expect("the request is sent");
        let [multiple, incr] = ["MULTIPLE", "INCR"].map(|name| intern_on(connection, name));
        Self {
            connection,
            window,
            selection,
            multiple,
            incr,
        }
    }

    /// Ask for each target of `pairs` into the property beside it, at `time`:
    /// the pairs as the owner left them, or `None` when it refused.
    pub(super) fn ask(
        &self,
        pairs: &[xproto::Atom],
        time: xproto::Timestamp,
        turn: impl Fn(),
    ) -> Option<Vec<xproto::Atom>> {
        self.connection
            .change_property32(
                PropMode::REPLACE,
                self.window,
                self.multiple,
                intern_on(self.connection, "ATOM_PAIR"),
                pairs,
            )
            .expect("the request is sent");
        self.convert(self.multiple, time, turn)?;
        Some(
            self.connection
                .get_property(false, self.window, self.multiple, AtomEnum::ANY, 0, 256)
                .expect("the request is sent")
                .reply()
                .expect("the server answers")
                .value32()
                .expect("the pairs are atoms")
                .collect::<Vec<xproto::Atom>>(),
        )
    }

    /// Ask for a `MULTIPLE` named by `property` as it stands, and wait for
    /// the answer.
    fn convert(
        &self,
        property: xproto::Atom,
        time: xproto::Timestamp,
        turn: impl Fn(),
    ) -> Option<()> {
        self.connection
            .convert_selection(self.window, self.selection, self.multiple, property, time)
            .expect("the request is sent");
        self.connection.flush().expect("the request is sent");
        let deadline = Instant::now() + STEP;
        loop {
            turn();
            match self
                .connection
                .poll_for_event()
                .expect("the connection holds")
            {
                Some(Event::SelectionNotify(notify)) => {
                    assert_eq!(notify.target, self.multiple, "one answer for the request");
                    return (notify.property != NONE).then_some(());
                }
                Some(_) => {}
                None => {
                    assert!(Instant::now() < deadline, "the request was never answered");
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
    }

    /// Take each of `properties`, every `INCR` one a chunk at a time, waiting
    /// `pace` before each chunk; `None` for one the owner left unfinished.
    pub(super) fn take(&self, properties: &[xproto::Atom], pace: Duration) -> Vec<Option<Taken>> {
        let mut taken: Vec<(bool, Taken)> = properties
            .iter()
            .map(|property| self.take_one(*property))
            .map(|(kind, bytes)| {
                if kind == self.incr {
                    (false, (NONE, Vec::new()))
                } else {
                    (true, (kind, bytes))
                }
            })
            .collect();
        let deadline = Instant::now() + STEP / 2;
        while taken.iter().any(|(done, _)| !done) && Instant::now() < deadline {
            let Some(event) = self
                .connection
                .poll_for_event()
                .expect("the connection holds")
            else {
                std::thread::sleep(Duration::from_millis(1));
                continue;
            };
            let Event::PropertyNotify(changed) = event else {
                continue;
            };
            let Some(at) = properties
                .iter()
                .position(|property| *property == changed.atom)
            else {
                continue;
            };
            let (done, (kind, bytes)) = &mut taken[at];
            if *done || changed.state != xproto::Property::NEW_VALUE {
                continue;
            }
            std::thread::sleep(pace);
            let (chunk_kind, chunk) = self.take_one(changed.atom);
            // The report of a value taken already, the `INCR` one among them.
            if chunk_kind == NONE {
                continue;
            }
            *kind = chunk_kind;
            *done = chunk.is_empty();
            bytes.extend(chunk);
        }
        taken
            .into_iter()
            .map(|(done, taken)| done.then_some(taken))
            .collect()
    }

    fn take_one(&self, property: xproto::Atom) -> Taken {
        let reply = self
            .connection
            .get_property(true, self.window, property, AtomEnum::ANY, 0, u32::MAX)
            .expect("the request is sent")
            .reply()
            .expect("the server answers");
        (reply.type_, reply.value)
    }
}

/// Every target of one request is answered into its own property, a long text
/// a chunk at a time in each form, before its requestor is told once; a target
/// the clipboard does not have, or one with no property, is the only one
/// refused, by `None` in its pair.
#[test]
fn a_multiple_answers_each_target_into_its_own_property() {
    let Some(_server) = server() else {
        return;
    };
    let owner = clipboard();
    let requestor = Requestor::on(None, "CLIPBOARD");
    let connection = &requestor.connection;
    let reads = ReadsMany::of(connection, requestor.window, requestor.selection);
    let atom = |name: &str| intern_on(connection, name);
    let long = "long ".repeat(2 * MAX_CHUNK / 5);
    for (case, text) in [("a short text", "copied"), ("a long text", long.as_str())] {
        copy(&owner, ClipboardWrite::text(text.to_owned()));
        let properties = ["FLUI_A", "FLUI_B", "FLUI_C", "FLUI_D", "FLUI_E"].map(atom);
        let [first, second, third, fourth, fifth] = properties;
        let [utf8, latin1, image, saves] =
            ["UTF8_STRING", "STRING", "image/png", "SAVE_TARGETS"].map(atom);
        let asked = [
            utf8,
            first,
            image,
            second,
            latin1,
            third,
            requestor.targets,
            fourth,
            saves,
            fifth,
            utf8,
            NONE,
        ];
        let answered = reads
            .ask(&asked, x11rb::CURRENT_TIME, || {})
            .unwrap_or_else(|| panic!("{case}: the request is answered"));
        let mut expected = asked;
        expected[2..4].fill(NONE);
        expected[10..12].fill(NONE);
        assert_eq!(answered, expected, "{case}: the refused pairs alone");

        let taken = reads.take(&properties, Duration::ZERO);
        let whole = |kind: xproto::Atom, bytes: &[u8]| Some((kind, bytes.to_vec()));
        assert!(taken[0] == whole(utf8, text.as_bytes()), "{case}: UTF-8");
        assert_eq!(taken[1], whole(NONE, b""), "{case}: nothing for an image");
        assert!(
            taken[2] == whole(latin1, text.as_bytes()),
            "{case}: Latin-1"
        );
        let targets = taken[3]
            .as_ref()
            .expect("the targets are whole")
            .1
            .as_chunks::<4>()
            .0
            .iter()
            .map(|atom| u32::from_ne_bytes(*atom))
            .collect::<Vec<xproto::Atom>>();
        for offered in [utf8, latin1, saves, atom("MULTIPLE")] {
            assert!(targets.contains(&offered), "{case}: a target is offered");
        }
        assert_eq!(
            taken[4],
            whole(atom("NULL"), b""),
            "{case}: a marker with nothing to say"
        );
    }
}

/// A `MULTIPLE` whose pairs cannot be read is refused whole.
#[test]
fn a_multiple_with_no_pairs_to_read_is_refused() {
    let Some(_server) = server() else {
        return;
    };
    let owner = clipboard();
    copy(&owner, ClipboardWrite::text("copied"));
    let requestor = Requestor::on(None, "CLIPBOARD");
    let connection = &requestor.connection;
    let reads = ReadsMany::of(connection, requestor.window, requestor.selection);
    let property = intern_on(connection, "FLUI_PAIRS");
    let utf8 = requestor.utf8;
    let past_the_limit = vec![utf8; 2 * 33];
    for (case, pairs) in [
        ("no property", None),
        ("a target with no property", Some(vec![utf8])),
        ("more than any owner offers", Some(past_the_limit)),
    ] {
        if let Some(pairs) = pairs {
            assert_eq!(
                reads.ask(&pairs, x11rb::CURRENT_TIME, || {}),
                None,
                "{case}"
            );
        } else {
            assert_eq!(
                reads.convert(NONE, x11rb::CURRENT_TIME, || {}),
                None,
                "{case}"
            );
            assert_eq!(
                reads.convert(property, x11rb::CURRENT_TIME, || {}),
                None,
                "{case}: the one named is not there"
            );
        }
    }
    connection
        .change_property8(
            PropMode::REPLACE,
            requestor.window,
            property,
            AtomEnum::STRING,
            b"text",
        )
        .expect("the request is sent");
    assert_eq!(
        reads.convert(property, x11rb::CURRENT_TIME, || {}),
        None,
        "bytes are no pairs"
    );
}

/// The primary selection's closure is asked once for every form a `MULTIPLE`
/// names.
#[test]
fn a_multiple_of_the_primary_selection_asks_the_application_once() {
    let Some(_server) = server() else {
        return;
    };
    let owner = clipboard();
    let asked = Rc::new(Cell::new(0));
    offer_primary(&owner, counted("selected", &asked));
    let requestor = Requestor::new();
    let connection = &requestor.connection;
    let reads = ReadsMany::of(connection, requestor.window, requestor.selection);
    let properties = ["FLUI_A", "FLUI_B"].map(|name| intern_on(connection, name));
    let latin1 = xproto::Atom::from(AtomEnum::STRING);
    let pairs = [requestor.utf8, properties[0], latin1, properties[1]];
    assert_eq!(
        reads.ask(&pairs, x11rb::CURRENT_TIME, || owner.deliver()),
        Some(pairs.to_vec())
    );
    assert_eq!(
        reads.take(&properties, Duration::ZERO),
        [requestor.utf8, latin1].map(|kind| Some((kind, b"selected".to_vec())))
    );
    assert_eq!(asked.get(), 1, "one closure call answers both");
}
