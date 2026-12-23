//! The decidable half of the web backend's HTML drag and drop
//! (`drag::web::mapping`): effect names, what a hovering drag offers by
//! its `DataTransfer` types and files, and how payloads travel as strings.
//! The DOM side runs in Chrome (`tests/web_browser.rs`).

use std::cell::RefCell;
use std::num::NonZeroU64;
use std::rc::Rc;
use std::sync::Arc;

use super::{
    DomSource, ProviderPanicked, action_of, allowed_of, drop_effect, effect_allowed_of, offered,
    payload_of, serve_stored, stored, told_effect,
};
use crate::drag::offers::{format_of, payload_of_bytes};
use flui_foundation::{DataTransferId, DragSessionId, UiRuntimeId};
use flui_platform::transfer::data::{
    DataTransferOffer, DropConclusion, DropFeedback, Mime, RepresentationDescriptor,
    RepresentationIndex, TransferActions, TransferError, TransferFormat, TransferPayload,
};
use flui_platform::transfer::drag::{DragSessionKey, OsDragProvider, OsDragTerms, ProcessNonce};

fn effect_names_round_trip_the_actions() {
    for actions in [
        TransferActions::empty(),
        TransferActions::COPY,
        TransferActions::MOVE,
        TransferActions::LINK,
        TransferActions::COPY | TransferActions::MOVE,
        TransferActions::COPY | TransferActions::LINK,
        TransferActions::LINK | TransferActions::MOVE,
        TransferActions::all(),
    ] {
        let effect = effect_allowed_of(actions);
        assert_eq!(allowed_of(effect, false), actions, "{actions:?}");
        let mut of_files = actions;
        of_files.remove(TransferActions::MOVE);
        assert_eq!(allowed_of(effect, true), of_files, "{actions:?} of files");
    }
    // A drag from outside the page permits everything.
    assert_eq!(allowed_of("uninitialized", false), TransferActions::all());
    assert_eq!(action_of("copy"), TransferActions::COPY);
    assert_eq!(action_of("none"), TransferActions::empty());
}

fn the_drop_effect_names_one_accepted_action_the_drag_permits() {
    let accept = |actions| DropFeedback {
        accept: Some(actions),
    };
    let both = TransferActions::COPY | TransferActions::MOVE;
    assert_eq!(drop_effect(accept(TransferActions::MOVE), both), "move");
    assert_eq!(drop_effect(accept(both), both), "copy", "one action");
    assert_eq!(
        drop_effect(accept(TransferActions::LINK), both),
        "none",
        "not permitted"
    );
    assert_eq!(
        drop_effect(DropFeedback::default(), both),
        "none",
        "declined"
    );
}

fn a_drop_is_told_as_its_target_concluded_it() {
    for (effect, conclusion, told) in [
        ("move", Some(DropConclusion::Taken), "move"),
        ("move", Some(DropConclusion::Failed), "none"),
        ("move", None, "none"),
        ("copy", Some(DropConclusion::Failed), "none"),
        ("copy", None, "copy"),
        ("link", None, "link"),
    ] {
        assert_eq!(
            told_effect(effect, conclusion),
            told,
            "{effect}, {conclusion:?}"
        );
    }
}

fn a_hover_offers_the_types_flui_announces_then_the_files() {
    let key = DragSessionKey::new(
        ProcessNonce::from_raw(NonZeroU64::new(7).expect("nonzero")),
        UiRuntimeId::new_gen(2, flui_foundation::generation::Generation::FIRST),
        DragSessionId::from_wire(NonZeroU64::new(9).expect("nonzero")),
    );
    let identity = key.representation();
    let TransferFormat::Custom { mime } = &identity.format else {
        panic!("the identity is a custom type");
    };
    let identity_type = mime.as_str().to_owned();
    let types = [
        "text/plain",
        "chromium/x-drag-id",
        "text/uri-list",
        identity_type.as_str(),
        "not a media type",
        "application/x-app",
        "text/plain",
    ];
    let offer = offered(types, ["image/png", ""]);
    let sources: Vec<&DomSource> = offer.iter().map(|(source, _)| source).collect();
    assert_eq!(
        sources,
        [
            &DomSource::Data("text/plain".to_owned()),
            &DomSource::Data("text/uri-list".to_owned()),
            &DomSource::Data(identity_type.clone()),
            &DomSource::Data("application/x-app".to_owned()),
            &DomSource::File(0),
            &DomSource::File(1),
        ]
    );
    let formats: Vec<&TransferFormat> = offer.iter().map(|(_, known)| &known.format).collect();
    assert_eq!(formats[0], &TransferFormat::Text);
    assert_eq!(formats[1], &TransferFormat::UriList);
    assert_eq!(
        formats[4],
        &TransferFormat::Image {
            mime: Mime::new("image/png")
        }
    );
    assert_eq!(
        formats[5],
        &TransferFormat::Custom {
            mime: Mime::new("application/octet-stream")
        }
    );
    assert_eq!(offer[2].1.declared_len, Some(0), "the identity is empty");
    // The identity a hover reads names the session.
    let representations: Arc<[RepresentationDescriptor]> =
        offer.into_iter().map(|(_, known)| known).collect();
    let offer = DataTransferOffer::new(
        DataTransferId::new_gen(0, flui_foundation::generation::Generation::FIRST),
        representations,
    );
    assert_eq!(DragSessionKey::from_offer(&offer), Some(key));
    assert_eq!(format_of("Files"), None);
}

/// Another page names any number of types and files, of any length: a hover
/// is read from the first `MAX_OFFERED_TYPES` of each, an over-long type
/// among them left out, a file keeping its index in the drag's files.
fn a_hover_offers_no_more_types_than_every_host_reads() {
    use crate::drag::offers::{MAX_OFFERED_TYPES, MAX_TYPE_LEN};

    let long = format!("application/{}", "x".repeat(MAX_TYPE_LEN));
    let types: Vec<String> = std::iter::once(long.clone())
        .chain((0..10_000).map(|n| format!("application/x-{n}")))
        .collect();
    let files: Vec<String> = std::iter::once(long)
        .chain((0..10_000).map(|_| "image/png".to_owned()))
        .collect();
    let offer = offered(
        types.iter().map(String::as_str),
        files.iter().map(String::as_str),
    );
    let (data, files): (Vec<_>, Vec<_>) = offer
        .iter()
        .partition(|(source, _)| matches!(source, DomSource::Data(_)));
    assert_eq!(data.len(), MAX_OFFERED_TYPES - 1);
    assert_eq!(files.len(), MAX_OFFERED_TYPES - 1);
    assert_eq!(
        files[0].0,
        DomSource::File(1),
        "the over-long file is left out"
    );
    assert_eq!(
        files.last().map(|(source, _)| source.clone()),
        Some(DomSource::File(MAX_OFFERED_TYPES - 1))
    );
}

fn payloads_travel_as_the_strings_the_browser_stores() {
    let list = "# comment\r\nhttps://a.example/\r\n\r\nfile:///tmp/x\r\n";
    let uris = payload_of(&TransferFormat::UriList, list.to_owned());
    let TransferPayload::Custom { mime, bytes } = &uris else {
        panic!("a uri list is the browser's string");
    };
    assert_eq!(
        (mime.as_str(), &**bytes),
        ("text/uri-list", list.as_bytes())
    );
    let text = RepresentationDescriptor {
        format: TransferFormat::Text,
        declared_len: None,
    };
    assert_eq!(
        stored(&text, &TransferPayload::Text("hello".to_owned())),
        Some(("text/plain".to_owned(), "hello".to_owned()))
    );
    let custom = RepresentationDescriptor {
        format: TransferFormat::Custom {
            mime: Mime::new("application/x-app"),
        },
        declared_len: None,
    };
    let bytes = |raw: &[u8]| TransferPayload::Custom {
        mime: Mime::new("application/x-app"),
        bytes: Arc::from(raw),
    };
    assert_eq!(
        stored(&custom, &bytes(b"{}")),
        Some(("application/x-app".to_owned(), "{}".to_owned()))
    );
    assert_eq!(stored(&custom, &bytes(&[0xff, 0xfe])), None, "not a string");
    let uri_list = RepresentationDescriptor {
        format: TransferFormat::UriList,
        declared_len: None,
    };
    assert_eq!(
        stored(&uri_list, &uris).map(|(_, text)| text),
        Some(list.to_owned())
    );
}

/// A dropped file, and an image a page stored as a string, resolve as the
/// format they were announced as: the bytes of the image's container for
/// `image/*`, of the type's essence otherwise.
fn dropped_images_resolve_as_the_image_they_announced() {
    let offer = offered(["image/svg+xml"], ["image/png", "application/pdf"]);
    let resolve =
        |index: usize, bytes: &[u8]| payload_of_bytes(&offer[index].1.format, bytes.to_vec());
    let carried = |payload: TransferPayload| match payload {
        TransferPayload::Custom { mime, bytes } => (mime.as_str().to_owned(), bytes.to_vec()),
        other => panic!("a file is its bytes, not {other:?}"),
    };
    assert_eq!(
        carried(resolve(1, b"\x89PNG")),
        ("image/png".to_owned(), b"\x89PNG".to_vec())
    );
    assert_eq!(
        carried(resolve(2, b"%PDF")),
        ("application/pdf".to_owned(), b"%PDF".to_vec())
    );
    assert_eq!(
        carried(payload_of(&offer[0].1.format, "<svg/>".to_owned())),
        ("image/svg+xml".to_owned(), b"<svg/>".to_vec())
    );
}

/// `dragstart` stores what the provider serves; a refusal leaves one
/// representation out, a panic is contained and stops the serving, so the
/// source can end its session.
fn a_provider_panic_at_dragstart_is_contained_and_reported() {
    let text = RepresentationDescriptor {
        format: TransferFormat::Text,
        declared_len: None,
    };
    let html = RepresentationDescriptor {
        format: TransferFormat::Html,
        declared_len: None,
    };
    let uris = RepresentationDescriptor {
        format: TransferFormat::UriList,
        declared_len: None,
    };
    let key = DragSessionKey::new(
        ProcessNonce::from_raw(NonZeroU64::MIN),
        UiRuntimeId::new(1),
        DragSessionId::from_wire(NonZeroU64::MIN),
    );
    let terms = OsDragTerms::try_new(key, vec![text, html, uris], TransferActions::COPY)
        .expect("three media types under COPY");
    let identity = key.representation().format;
    let TransferFormat::Custom { mime: identity } = identity else {
        panic!("the identity is a custom media type")
    };
    let asked = Rc::new(RefCell::new(Vec::new()));
    let serving = |panics: bool| -> OsDragProvider {
        let asked = Rc::clone(&asked);
        Box::new(move |RepresentationIndex(index)| {
            asked.borrow_mut().push(index);
            match index {
                0 => Ok(TransferPayload::Text("dragged".to_owned())),
                1 if panics => panic!("a lazy payload panicked"),
                1 => Err(TransferError::SourceGone),
                2 => Ok(TransferPayload::Text("https://example.com".to_owned())),
                _ => Ok(TransferPayload::Custom {
                    mime: Mime::new(flui_platform::transfer::drag::IDENTITY_ESSENCE),
                    bytes: Arc::from(Vec::new()),
                }),
            }
        })
    };
    assert_eq!(
        serve_stored(&terms, &mut serving(false)),
        Ok(vec![
            ("text/plain".to_owned(), "dragged".to_owned()),
            ("text/uri-list".to_owned(), "https://example.com".to_owned()),
            (identity.as_str().to_owned(), String::new()),
        ]),
        "a refused representation is left out; the identity is stored last"
    );
    asked.borrow_mut().clear();
    assert_eq!(
        serve_stored(&terms, &mut serving(true)),
        Err(ProviderPanicked)
    );
    assert_eq!(*asked.borrow(), [0, 1], "nothing is asked after the panic");
}

#[test]
fn html_drag_drop_table() {
    crate::table_test::run_table(
        "html_drag_drop_table",
        &[
            (
                "effect_names_round_trip_the_actions",
                effect_names_round_trip_the_actions,
            ),
            (
                "the_drop_effect_names_one_accepted_action_the_drag_permits",
                the_drop_effect_names_one_accepted_action_the_drag_permits,
            ),
            (
                "a_drop_is_told_as_its_target_concluded_it",
                a_drop_is_told_as_its_target_concluded_it,
            ),
            (
                "a_hover_offers_the_types_flui_announces_then_the_files",
                a_hover_offers_the_types_flui_announces_then_the_files,
            ),
            (
                "a_hover_offers_no_more_types_than_every_host_reads",
                a_hover_offers_no_more_types_than_every_host_reads,
            ),
            (
                "payloads_travel_as_the_strings_the_browser_stores",
                payloads_travel_as_the_strings_the_browser_stores,
            ),
            (
                "dropped_images_resolve_as_the_image_they_announced",
                dropped_images_resolve_as_the_image_they_announced,
            ),
            (
                "a_provider_panic_at_dragstart_is_contained_and_reported",
                a_provider_panic_at_dragstart_is_contained_and_reported,
            ),
        ],
    );
}
