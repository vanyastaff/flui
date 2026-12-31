//! The seats' text inputs as the dispatch reaches them: what a seat's text
//! input reported reaches its window in order with the seat's going.

use std::cell::{Cell, RefCell};
use std::io::Read;
use std::os::unix::net::UnixStream;
use std::rc::{Rc, Weak};

use flui_platform::WindowId;
use flui_platform::text::store::{TextStore, TextStoreHost};
use flui_testing::text_store_kit::InMemoryTextStore;
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_registry::WlRegistry;
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Proxy};
use wayland_protocols::wp::text_input::zv3::client::zwp_text_input_manager_v3::ZwpTextInputManagerV3;
use wayland_protocols::wp::text_input::zv3::client::zwp_text_input_v3::ZwpTextInputV3;

use super::{SeatTexts, SeatWire, WindowText, whole};
use crate::owner::linux::wayland::{
    SeatText, SeatWindowText, TextEvent, TextRecorder, TextWire, WaylandState,
};
use crate::text::linux::text_input::{TextInputClient, TextInputWire};

/// The seats' queue as the dispatch fills it.
#[derive(Default)]
struct Queued(RefCell<Vec<TextWire>>);

impl Queued {
    fn take(&self) -> Vec<TextWire> {
        std::mem::take(&mut *self.0.borrow_mut())
    }
}

impl TextRecorder for Queued {
    fn record_text(&self, wire: TextWire) {
        self.0.borrow_mut().push(wire);
    }
}

/// Mutter and KWin answer an `enable` alone with the preedit they have: the field of a
/// window that a seat's text input enters is enabled past a `disable` of its own.
#[test]
fn a_seats_text_input_is_disabled_before_it_is_enabled() {
    let (socket, _compositor) = UnixStream::pair().expect("a socket pair");
    let connection = Connection::from_socket(socket).expect("a connection over the socket");
    let wire = Rc::new(SeatWire {
        object: ZwpTextInputV3::inert(connection.backend().downgrade()),
        commits: Cell::new(0),
        last_word: RefCell::default(),
        corner: RefCell::default(),
    });
    let client = TextInputClient::new();
    client.focus_store(Some(InMemoryTextStore::new("") as Rc<dyn TextStore>));
    client.entered(Rc::clone(&wire) as Rc<dyn TextInputWire>);
    assert_eq!(wire.commits(), 2);
    client.focus_store(Some(InMemoryTextStore::new("") as Rc<dyn TextStore>));
    assert_eq!(wire.commits(), 4);
}

#[test]
fn a_seat_gone_in_a_dispatch_keeps_what_its_input_method_sent_first() {
    // The seat goes, or the manager every text input came from.
    for manager_removed in [false, true] {
        // Objects of a connection no compositor answers: requests on them are
        // dropped, and events are the test's to record.
        let (socket, _compositor) = UnixStream::pair().expect("a socket pair");
        let connection = Connection::from_socket(socket).expect("a connection over the socket");
        let backend = connection.backend().downgrade();
        let queue = connection.new_event_queue::<WaylandState>();
        let queued = Rc::new(Queued::default());
        let recorder: Weak<dyn TextRecorder> =
            Rc::downgrade(&(Rc::clone(&queued) as Rc<dyn TextRecorder>));
        let seat = WlSeat::inert(backend.clone());
        let surface = WlSurface::inert(backend.clone());

        let texts = SeatTexts::new();
        texts.objects.borrow_mut().manager = Some((7, ZwpTextInputManagerV3::inert(backend)));
        texts.seat_added(&seat, &queue.handle(), &recorder);
        let text = Rc::new(WindowText::new());
        let store = InMemoryTextStore::new("");
        text.client()
            .expect("the window's client on its thread")
            .focus_store(Some(Rc::clone(&store) as Rc<dyn TextStore>));
        texts.attach(
            WindowId::try_from_raw(1).expect("a nonzero window id"),
            &surface,
            &(Rc::clone(&text) as Rc<dyn SeatWindowText>),
        );
        let (input, wire) = {
            let objects = texts.objects.borrow();
            let held = &objects.inputs[0];
            (held.wire.object.id(), Rc::clone(&held.wire))
        };
        texts.deliver(TextWire {
            input: input.clone(),
            event: TextEvent::Enter(surface),
        });

        // One dispatch records the input method's commit, and then removes
        // the seat before anything recorded is delivered.
        queued.record_text(TextWire {
            input: input.clone(),
            event: TextEvent::Commit(Some("typed".into())),
        });
        queued.record_text(TextWire {
            input,
            event: TextEvent::Done(wire.commits.get()),
        });
        if manager_removed {
            texts.global_removed(7);
        } else {
            texts.seat_removed(&seat);
        }
        for recorded in queued.take() {
            texts.deliver(recorded);
        }

        assert_eq!(
            store.text(),
            "typed",
            "manager_removed={manager_removed}: the commit reached the field"
        );
        assert_eq!(
            texts.objects.borrow().inputs.len(),
            0,
            "manager_removed={manager_removed}: the text input is gone once delivered"
        );
    }
}

/// The globals the compositor would announce, asked for by name.
struct Globals;

wayland_client::delegate_noop!(Globals: ignore WlRegistry);
wayland_client::delegate_noop!(Globals: ignore WlCompositor);
wayland_client::delegate_noop!(Globals: ignore WlSeat);
wayland_client::delegate_noop!(Globals: ignore WlSurface);

/// Where the last `set_cursor_rectangle` of text input `input` put the caret, in what `compositor`
/// was sent since it was last read.
fn caret_told(compositor: &mut UnixStream, input: u32) -> Option<(i32, i32)> {
    const SET_CURSOR_RECTANGLE: u32 = 6;
    let mut sent = [0; 4096];
    let read = compositor.read(&mut sent).expect("requests were flushed");
    let word = |at: usize| {
        let bytes = sent[at..at + 4].try_into().expect("four bytes");
        u32::from_ne_bytes(bytes)
    };
    let (mut at, mut told) = (0, None);
    while at < read {
        let (object, header) = (word(at), word(at + 4));
        if (object, header & 0xffff) == (input, SET_CURSOR_RECTANGLE) {
            told = Some((word(at + 8).cast_signed(), word(at + 12).cast_signed()));
        }
        at += usize::try_from(header >> 16).expect("a message's size");
    }
    told
}

/// A menu that grabs takes the seat's text input to its popup, whose page is in the window's tree:
/// what the input method writes reaches the field focused there, and the caret is told from the
/// popup's corner, wherever the popup is moved.
///
/// Red-check: take the popup's surface for one of no window, the caret for the window's, or a move
/// for one the input method hears of with the next text.
/// ```diff linux
/// src/text/linux/wayland.rs
/// -        let popup = self.popups.iter().find(|held| held.surface == *surface)?;
/// -        Some((popup.window, Rc::clone(&popup.corner)))
/// +        None
/// ```
/// ```diff linux
/// src/text/linux/wayland.rs
/// -        let (left, top) = self.corner.borrow().get();
/// +        let (left, top) = (0.0, 0.0);
/// ```
/// ```diff linux
/// src/text/linux/wayland.rs
/// -            contain_owner_callback(|| client.surface_moved(&*wire));
/// +            let _ = (client, wire);
/// ```
#[test]
fn a_field_on_a_popup_keeps_its_input_method() {
    let (socket, mut compositor) = UnixStream::pair().expect("a socket pair");
    let connection = Connection::from_socket(socket).expect("a connection over the socket");
    let patience = Some(std::time::Duration::from_secs(5));
    compositor.set_read_timeout(patience).expect("a socket");
    let globals = connection.new_event_queue::<Globals>();
    let globals = globals.handle();
    let queue = connection.new_event_queue::<WaylandState>();
    let registry = connection.display().get_registry(&globals, ());
    let maker: WlCompositor = registry.bind(1, 4, &globals, ());
    let seat: WlSeat = registry.bind(2, 5, &globals, ());
    let [window, popup] = [(); 2].map(|()| maker.create_surface(&globals, ()));

    let queued: Rc<dyn TextRecorder> = Rc::new(Queued::default());
    let texts = SeatTexts::new();
    let manager = registry.bind(7, 1, &queue.handle(), ());
    texts.objects.borrow_mut().manager = Some((7, manager));
    texts.seat_added(&seat, &queue.handle(), &Rc::downgrade(&queued));
    let text = Rc::new(WindowText::new());
    let store = InMemoryTextStore::new("");
    let client = text.client().expect("the window's client");
    client.focus_store(Some(Rc::clone(&store) as Rc<dyn TextStore>));
    let id = WindowId::try_from_raw(1).expect("a nonzero window id");
    texts.attach(id, &window, &(Rc::clone(&text) as Rc<dyn SeatWindowText>));
    texts.attach_popup(id, &popup);
    texts.popup_placed(&popup, (100.0, -20.0));

    let wire = Rc::clone(&texts.objects.borrow().inputs[0].wire);
    let deliver = |event| {
        let input = wire.object.id();
        texts.deliver(TextWire { input, event });
    };
    let mut caret = || {
        connection.flush().expect("the socket takes them");
        caret_told(&mut compositor, wire.object.id().protocol_id())
    };
    deliver(TextEvent::Enter(window));
    assert_eq!(caret(), Some((0, 0)));
    deliver(TextEvent::Leave);
    deliver(TextEvent::Enter(popup.clone()));
    assert_eq!(caret(), Some((-100, 20)));

    texts.popup_placed(&popup, (0.0, 30.0));
    assert_eq!(
        caret(),
        Some((0, -30)),
        "a move alone tells the caret again"
    );
    deliver(TextEvent::Commit(Some("a".into())));
    deliver(TextEvent::Done(wire.commits.get()));
    assert_eq!(store.text(), "a");
    let advance = whole(InMemoryTextStore::ADVANCE);
    assert_eq!(caret(), Some((advance, -30)));

    deliver(TextEvent::Leave);
    texts.detach_popup(&popup);
    deliver(TextEvent::Enter(popup));
    deliver(TextEvent::Commit(Some("b".into())));
    deliver(TextEvent::Done(wire.commits.get()));
    assert_eq!(store.text(), "a", "a popup that went is in no window");
}
