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

/// A drag of one text, which tells `on_end` how it ended.
pub(in crate::drag::apple) fn own_drag(on_end: OsDragEndHook) -> OwnDrag {
    let terms = terms(&[TransferFormat::Text]);
    let mut provider: OsDragProvider = Box::new(|_| Ok(TransferPayload::Text("moved".into())));
    let promised = std::mem::take(&mut items_from(&terms, &mut provider)[0].promised);
    OwnDrag::new(&terms, promised, provider, on_end)
}

#[test]
fn a_drags_data_is_served_by_its_type_until_nobody_can_ask() {
    let text = "public.utf8-plain-text";
    let drag = own_drag(Box::new(|_| ()));
    assert_eq!(drag.promised().collect::<Vec<_>>(), [text]);
    assert_eq!(drag.allowed, MOVE_OR_COPY);
    assert_eq!(drag.serve_type("public.html"), None);
    // Another application reads after the session ended.
    drag.session_ended(Some(TransferActions::COPY));
    let served = drag.serve_type(text).expect("served");
    assert_eq!(&*bytes_of(&served), b"moved");

    for over in [
        |drag: &OwnDrag| drag.session_ended(None),
        |drag: &OwnDrag| drag.concluded(DropConclusion::Taken),
        OwnDrag::abandon,
    ] {
        let drag = own_drag(Box::new(|_| ()));
        over(&drag);
        assert_eq!(drag.serve_type(text), None);
    }
}

#[test]
fn a_list_whose_source_panics_leaves_one_item() {
    let terms = terms(&[TransferFormat::Text, TransferFormat::UriList]);
    let mut provider: OsDragProvider = Box::new(|_| panic!("the source"));
    let items = items_from(&terms, &mut provider);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].promised.len(), 1, "the text is offered still");
}

#[test]
fn a_drag_that_offers_its_identity_alone_is_of_the_application() {
    let drag = |formats: &[TransferFormat]| {
        let provider: OsDragProvider = Box::new(|_| Err(TransferError::SourceGone));
        OwnDrag::new(&terms(formats), Vec::new(), provider, Box::new(|_| ()))
    };
    assert!(drag(&[]).is_of_the_application());
    assert!(!drag(&[TransferFormat::Text]).is_of_the_application());
}

/// Another application reads the markup of a drag as UTF-8, under either name an offer gives it.
///
/// Red-check: write it without the mark.
/// ```diff
/// src/drag/apple/session.rs
/// -        TransferPayload::Html(markup) => Cow::Owned(marked(markup.as_bytes())),
/// +        TransferPayload::Html(markup) => Cow::Borrowed(markup.as_bytes()),
/// ```
#[test]
fn the_markup_of_a_drag_says_that_it_is_utf_8() {
    let custom = TransferPayload::Custom {
        mime: "text/html".parse().expect("a media type"),
        bytes: b"<b>x</b>".as_slice().into(),
    };
    for payload in [TransferPayload::Html("<b>x</b>".to_owned()), custom] {
        assert_eq!(&*bytes_of(&payload), b"<meta charset='utf-8'><b>x</b>");
    }
}
