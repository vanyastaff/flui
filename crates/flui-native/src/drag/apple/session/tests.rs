//! The items of a drag that leaves a window, and its end.

use std::cell::RefCell;
use std::num::NonZeroU64;
use std::rc::Rc;
use std::sync::Arc;

use flui_foundation::generation::Generation;
use flui_foundation::{DragSessionId, UiRuntimeId};
use flui_platform::transfer::data::{Mime, RepresentationDescriptor};
use flui_platform::transfer::drag::{DragSessionKey, ProcessNonce};

use super::*;

const MOVE_OR_COPY: TransferActions = TransferActions::COPY.union(TransferActions::MOVE);

fn terms(formats: &[TransferFormat]) -> OsDragTerms {
    let key = DragSessionKey::new(
        ProcessNonce::from_raw(NonZeroU64::MIN),
        UiRuntimeId::new_gen(1, Generation::FIRST),
        DragSessionId::from_wire(NonZeroU64::MIN),
    );
    let offered = formats
        .iter()
        .map(|format| RepresentationDescriptor {
            format: format.clone(),
            declared_len: None,
        })
        .collect();
    OsDragTerms::try_new(key, offered, MOVE_OR_COPY).expect("terms")
}

#[test]
fn each_uri_is_an_item_and_the_first_promises_the_rest() {
    let node = TransferFormat::Custom {
        mime: Mime::new("application/x-node"),
    };
    let terms = terms(&[TransferFormat::Text, TransferFormat::UriList, node]);
    let list = TransferPayload::Custom {
        mime: Mime::new("text/uri-list"),
        bytes: Arc::from(*b"# two\r\nfile:///a%20b\r\nhttps://flui.dev/\r\n"),
    };
    let promised = vec![
        ("public.utf8-plain-text".to_owned(), RepresentationIndex(0)),
        (
            "dev.flui.media-type.application-2fx-2dnode".to_owned(),
            RepresentationIndex(2),
        ),
    ];
    let first = Item {
        uri: Some(("public.file-url", "file:///a%20b".to_owned())),
        promised: promised.clone(),
    };
    let second = Item {
        uri: Some(("public.url", "https://flui.dev/".to_owned())),
        promised: Vec::new(),
    };
    assert_eq!(items(&terms, Some(&list)), [first, second]);
    let alone = Item {
        uri: None,
        promised,
    };
    assert_eq!(items(&terms, None), [alone], "a list that failed");
}

/// An ending, and what its source was told.
fn ending() -> (Ending, Rc<RefCell<Vec<OsDragEnd>>>) {
    let told = Rc::new(RefCell::new(Vec::new()));
    let heard = Rc::clone(&told);
    let hook = Box::new(move |end| heard.borrow_mut().push(end));
    (Ending::new(MOVE_OR_COPY, hook), told)
}

fn tell(end: Told) {
    if let Some((hook, end)) = end {
        hook(end);
    }
}

#[test]
fn another_applications_answer_ends_the_drag() {
    let cases = [
        (
            Some(TransferActions::MOVE),
            OsDragEnd::Dropped(TransferActions::MOVE),
        ),
        (None, OsDragEnd::Cancelled),
        // An answer the source did not permit is no drop of it.
        (Some(TransferActions::LINK), OsDragEnd::Cancelled),
    ];
    for (answer, end) in cases {
        let (mut ending, told) = ending();
        tell(ending.session_ended(answer));
        tell(ending.session_ended(answer));
        tell(ending.abandoned());
        assert_eq!(*told.borrow(), [end], "{answer:?}");
    }
}

#[test]
fn a_drop_on_a_window_of_the_application_ends_once_its_target_has_the_data() {
    let action = TransferActions::MOVE;
    let cases = [
        (DropConclusion::Taken, OsDragEnd::Dropped(action)),
        (DropConclusion::Failed, OsDragEnd::Cancelled),
    ];
    for (conclusion, end) in cases {
        for session_first in [true, false] {
            let (mut ending, told) = ending();
            ending.dropped_here(action);
            if session_first {
                tell(ending.session_ended(Some(action)));
                assert!(told.borrow().is_empty(), "the target still reads");
                tell(ending.concluded(conclusion));
            } else {
                tell(ending.concluded(conclusion));
                assert!(told.borrow().is_empty(), "the session goes on");
                tell(ending.session_ended(Some(action)));
            }
            assert_eq!(*told.borrow(), [end], "{conclusion:?}, {session_first}");
        }
    }
}

#[test]
fn a_source_let_go_while_it_serves_is_not_kept() {
    let held = Rc::new(());
    let captured = Rc::clone(&held);
    let mut place = Provider::Held(Box::new(move |_| {
        let _ = &captured;
        Err(TransferError::SourceGone)
    }));
    let serving = place.take().expect("held");
    assert!(
        matches!(place.take(), Err(TransferError::Busy)),
        "asked again"
    );
    assert!(place.give_back(serving).is_none(), "kept for the next");

    let serving = place.take().expect("held");
    assert!(place.let_go().is_none(), "it runs");
    let refused = place.give_back(serving);
    assert!(refused.is_some(), "handed back to be dropped");
    drop(refused);
    assert_eq!(Rc::strong_count(&held), 1, "its captures are gone");
    assert!(matches!(place.take(), Err(TransferError::SourceGone)));
}
