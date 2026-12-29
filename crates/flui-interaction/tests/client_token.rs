//! A text-input client token names the connection of the owner that minted it.

use std::cell::RefCell;
use std::rc::Rc;

use flui_foundation::geometry::Bounds;
use flui_interaction::testing::InMemoryTextStore;
use flui_interaction::text_input::{
    DetachOutcome, TextInputBackend, TextInputClient, TextInputOwner,
};
use flui_platform::{ImeEvent, PlatformTextInput};

#[derive(Default)]
struct Platform {
    /// What the outgoing field still composed at each discard.
    discarded: RefCell<Vec<bool>>,
    outgoing: RefCell<Option<Rc<InMemoryTextStore>>>,
    allowed: RefCell<Vec<bool>>,
}

impl PlatformTextInput for Platform {
    fn set_ime_allowed(&self, allowed: bool) {
        self.allowed.borrow_mut().push(allowed);
    }

    fn set_ime_cursor_area(&self, _: Bounds<f64>) {}
    fn set_field_status(&self, _status: flui_platform::text::store::TextStoreStatus) {}

    fn discard_composition(&self) {
        let outgoing = self.outgoing.borrow().clone();
        let composing = outgoing.is_some_and(|store| store.composition().is_some());
        self.discarded.borrow_mut().push(composing);
    }
}

fn owner() -> (Rc<TextInputOwner>, Rc<Platform>) {
    let platform = Rc::new(Platform::default());
    (
        TextInputOwner::new(TextInputBackend::Push(platform.clone())),
        platform,
    )
}

fn client() -> TextInputClient {
    TextInputClient::new(InMemoryTextStore::new(""))
}

/// Two owners (two windows' text input) each attach their first field. A
/// late detach of window A's token sent to window B's owner is stale: B's
/// field stays attached and its input method stays enabled.
#[test]
fn a_token_detaches_only_on_the_owner_that_minted_it() {
    let (owner_a, _platform_a) = owner();
    let (owner_b, platform_b) = owner();
    let token_a = owner_a.handle().attach(client()).expect("attach on A");
    let token_b = owner_b.handle().attach(client()).expect("attach on B");

    assert_ne!(token_a, token_b, "tokens of two owners never compare equal");
    assert!(!owner_b.is_attached(token_a));
    assert!(matches!(
        owner_b
            .handle()
            .detach(token_a)
            .expect("detach on an open owner"),
        DetachOutcome::Stale
    ));
    assert!(owner_b.is_attached(token_b), "B's field is still attached");
    assert_eq!(
        *platform_b.allowed.borrow(),
        [true],
        "B's input method stays on"
    );
    assert!(owner_a.is_attached(token_a), "A's field is untouched");
}

/// A field that takes the input from one still composing takes it with a clean input method: the
/// platform forgets the old field's preedit, before that field commits it, so the next event is not
/// the old field's text.
///
/// Red-check: commit the outgoing field alone, and the platform is never asked.
/// ```diff
/// src/text_input/mod.rs
/// -            self.complete_in_place(store, &mut calls);
/// +            self.end_composition(&store, &mut calls);
/// +            self.retire_store(store, &mut calls);
///              // The outgoing store's commit may have closed the owner.
/// ```
#[test]
fn a_replaced_field_takes_its_preedit_along() {
    let (owner, platform) = owner();
    let outgoing = InMemoryTextStore::new("");
    *platform.outgoing.borrow_mut() = Some(Rc::clone(&outgoing));
    let _old = owner
        .handle()
        .attach(TextInputClient::new(outgoing.clone()))
        .expect("the first field");
    owner.dispatch(&ImeEvent::Preedit {
        text: "ka".to_owned(),
        cursor: Some((2, 2)),
    });
    assert!(outgoing.composition().is_some(), "the field composes");
    let _new = owner.handle().attach(client()).expect("the next field");
    assert_eq!(*platform.discarded.borrow(), [true]);
    assert_eq!(outgoing.composition(), None);
    assert_eq!(
        outgoing.text(),
        "ka",
        "the old field keeps what it composed"
    );
}
