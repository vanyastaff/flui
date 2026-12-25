//! The seats' text inputs as the dispatch reaches them: what a seat's text
//! input reported reaches its window in order with the seat's going.

use std::cell::{Cell, RefCell};
use std::os::unix::net::UnixStream;
use std::rc::{Rc, Weak};

use flui_platform::WindowId;
use flui_platform::text::store::{TextStore, TextStoreHost};
use flui_testing::text_store_kit::InMemoryTextStore;
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Proxy};
use wayland_protocols::wp::text_input::zv3::client::zwp_text_input_manager_v3::ZwpTextInputManagerV3;
use wayland_protocols::wp::text_input::zv3::client::zwp_text_input_v3::ZwpTextInputV3;

use super::{SeatTexts, SeatWire, WindowText};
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
