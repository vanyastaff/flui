//! A text-input client token names the connection of the owner that minted it.

use std::cell::RefCell;
use std::rc::Rc;

use flui_foundation::geometry::Bounds;
use flui_interaction::testing::InMemoryTextStore;
use flui_interaction::text_input::{
    DetachOutcome, TextInputBackend, TextInputClient, TextInputOwner,
};
use flui_platform::PlatformTextInput;

#[derive(Default)]
struct Platform {
    allowed: RefCell<Vec<bool>>,
}

impl PlatformTextInput for Platform {
    fn set_ime_allowed(&self, allowed: bool) {
        self.allowed.borrow_mut().push(allowed);
    }

    fn set_ime_cursor_area(&self, _: Bounds<f64>) {}
    fn set_field_status(&self, _status: flui_platform::text::store::TextStoreStatus) {}

    fn discard_composition(&self) {}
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
