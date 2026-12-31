//! The decidable half of the Win32 OLE drag and drop backend: format mapping,
//! the bytes each clipboard format carries, `DROPEFFECT` mapping and when the
//! drop source ends the modal loop. The COM side around it runs only on
//! Windows (the rest of `drag::windows`); when that loop asks for frames
//! is the owner's (`owner::modal_pace`).

#[cfg(not(target_arch = "wasm32"))]
use flui_foundation::testing::goals::Goals;
use std::path::PathBuf;
use std::sync::Arc;

use super::{
    DragContinuation, NativeFormat, actions_of, continue_drag, decode, effect_bits, encode,
    encode_text, identity_descriptor, native_format, offer_representations, os_loop_buttons,
    transfer_format,
};
use flui_platform::transfer::data::{
    Mime, TransferActions, TransferError, TransferFormat, TransferPayload,
};
use flui_platform::transfer::drag::IDENTITY_ESSENCE;

use crate::drag::file_drop::encode_paths;
use crate::drag::offers::{PathStyle, TransferUri};

const COPY: TransferActions = TransferActions::COPY;
const MOVE: TransferActions = TransferActions::MOVE;
const LINK: TransferActions = TransferActions::LINK;

/// Actions and `DROPEFFECT` bits map both ways.
fn effects_map_both_ways() {
    for actions in [COPY, MOVE, LINK, COPY | MOVE, COPY | MOVE | LINK] {
        assert_eq!(actions_of(effect_bits(actions)), actions);
    }
    // DROPEFFECT_SCROLL and unknown bits are no action.
    assert_eq!(actions_of(0x8000_0000 | 0x08), TransferActions::empty());
}

/// Each transfer format has one clipboard format; a foreign clipboard format
/// reads back as the transfer format it carries, and names that are not media
/// types are not announced.
fn formats_map_to_clipboard_formats_and_back() {
    let rows = [
        (TransferFormat::Text, NativeFormat::UnicodeText),
        (TransferFormat::Html, NativeFormat::Html),
        (TransferFormat::UriList, NativeFormat::FileDrop),
        (
            TransferFormat::Image {
                mime: Mime::new("image/png"),
            },
            NativeFormat::Named("PNG".into()),
        ),
        (
            TransferFormat::Image {
                mime: Mime::new("image/webp"),
            },
            NativeFormat::Named("image/webp".into()),
        ),
        (
            TransferFormat::Custom {
                mime: Mime::new("application/x-kanban-card"),
            },
            NativeFormat::Named("application/x-kanban-card".into()),
        ),
    ];
    for (format, native) in rows {
        assert_eq!(native_format(&format), native, "{format:?}");
        assert_eq!(transfer_format(&native), Some(format));
    }
    // The identity travels under its bare type; its parameters ride in the data.
    let identity = TransferFormat::Custom {
        mime: Mime::new(&format!(
            "{IDENTITY_ESSENCE};process=1;runtime=0.1;session=2"
        )),
    };
    let native = native_format(&identity);
    assert_eq!(native, NativeFormat::Named(IDENTITY_ESSENCE.into()));
    assert_eq!(
        transfer_format(&native),
        None,
        "read by identity_descriptor"
    );
    for name in [
        "Shell IDList Array",
        "FileGroupDescriptorW",
        "text/",
        "a b/c",
    ] {
        assert_eq!(
            transfer_format(&NativeFormat::Named(name.into())),
            None,
            "{name}"
        );
    }
}

/// A foreign data object's formats are announced in its order, once per
/// transfer format, with the identity last when it carries a well-formed one.
fn an_offer_lists_each_format_once_then_the_identity() {
    let full = format!("{IDENTITY_ESSENCE};process=9;runtime=1.1;session=3");
    let identity = identity_descriptor(format!("{full}\0").as_bytes()).expect("an identity");
    let offered = offer_representations(
        [
            NativeFormat::Named("Shell IDList Array".into()),
            NativeFormat::FileDrop,
            NativeFormat::UnicodeText,
            NativeFormat::Named("text/plain".into()),
            NativeFormat::FileDrop,
            NativeFormat::Named(IDENTITY_ESSENCE.into()),
        ],
        Some(identity),
    );
    let formats: Vec<_> = offered
        .iter()
        .map(|(_, descriptor)| descriptor.format.clone())
        .collect();
    assert_eq!(
        formats,
        [
            TransferFormat::UriList,
            TransferFormat::Text,
            TransferFormat::Custom {
                mime: Mime::new("text/plain")
            },
            TransferFormat::Custom {
                mime: Mime::new(&full)
            },
        ]
    );
    assert!(identity_descriptor(b"application/x-other;session=3").is_none());
    assert!(identity_descriptor(&[0xff, 0xfe]).is_none());
}

/// What a source serves in each format reads back as the same payload.
fn payloads_round_trip_through_their_clipboard_formats() {
    let path = PathBuf::from(r"C:\Users\flui\board – ✓.txt");
    let rows = [
        (
            TransferFormat::Text,
            TransferPayload::Text("drag 🙂 me".into()),
        ),
        (
            TransferFormat::Html,
            TransferPayload::Html("<p>dragged — <b>bold</b></p>".into()),
        ),
        (
            TransferFormat::UriList,
            TransferUri::list_payload([TransferUri::Path(path)], PathStyle::Windows),
        ),
        (
            TransferFormat::Custom {
                mime: Mime::new("application/x-card"),
            },
            TransferPayload::Custom {
                mime: Mime::new("application/x-card"),
                bytes: Arc::from(&[0_u8, 1, 255][..]),
            },
        ),
    ];
    for (format, payload) in rows {
        let native = native_format(&format);
        let bytes = encode(&native, &payload).expect("the payload fits its format");
        let back = decode(&native, &format, &bytes).expect("decodes");
        assert_eq!(format!("{back:?}"), format!("{payload:?}"), "{format:?}");
    }
    // A URI list with no local path has nothing CF_HDROP can carry.
    let remote = TransferUri::list_payload(
        [TransferUri::Uri("https://flui.dev".into())],
        PathStyle::Windows,
    );
    assert!(encode(&NativeFormat::FileDrop, &remote).is_none());
    // A payload of another kind than its format is not served.
    assert!(
        encode(
            &NativeFormat::UnicodeText,
            &TransferPayload::Html("x".into())
        )
        .is_none()
    );
}

/// Foreign allocations: text with no terminator ends at the allocation,
/// CF_HTML whose offsets name no bytes there are fails to decode, ANSI
/// file lists are read, and malformed bytes fail to decode.
fn foreign_allocations_decode_within_their_bounds() {
    let text: Vec<u8> = "abc".encode_utf16().flat_map(u16::to_le_bytes).collect();
    let decoded = decode(&NativeFormat::UnicodeText, &TransferFormat::Text, &text);
    assert!(matches!(decoded, Ok(TransferPayload::Text(text)) if text == "abc"));
    let mut padded = encode_text("hi");
    padded.extend_from_slice(&[0x41, 0, 0x42, 0]);
    let decoded = decode(&NativeFormat::UnicodeText, &TransferFormat::Text, &padded);
    assert!(matches!(decoded, Ok(TransferPayload::Text(text)) if text == "hi"));
    let lone_surrogate = [0x00, 0xd8, 0, 0];
    assert!(matches!(
        decode(
            &NativeFormat::UnicodeText,
            &TransferFormat::Text,
            &lone_surrogate
        ),
        Err(TransferError::Decode { .. })
    ));

    let out_of_range = b"Version:0.9\r\nStartFragment:0000009999\r\nEndFragment:0000099999\r\n";
    assert!(decode(&NativeFormat::Html, &TransferFormat::Html, out_of_range).is_err());

    let mut ansi = Vec::new();
    ansi.extend_from_slice(&20_u32.to_le_bytes());
    ansi.extend_from_slice(&[0; 12]);
    ansi.extend_from_slice(&0_i32.to_le_bytes());
    ansi.extend_from_slice(b"C:\\a.txt\0C:\\b.txt\0\0");
    let decoded = decode(&NativeFormat::FileDrop, &TransferFormat::UriList, &ansi);
    assert_eq!(
        decoded
            .as_ref()
            .ok()
            .and_then(|decoded| TransferUri::list_of(decoded, PathStyle::Windows)),
        Some(vec![
            TransferUri::Path(r"C:\a.txt".into()),
            TransferUri::Path(r"C:\b.txt".into()),
        ]),
        "{decoded:?}"
    );
    let wide = encode_paths(&[std::path::Path::new(r"C:\c.txt")]);
    assert!(
        decode(
            &NativeFormat::FileDrop,
            &TransferFormat::UriList,
            &wide[..10]
        )
        .is_err()
    );
}

/// The drop source ends the loop with a drop when the buttons that began the
/// drag are released, and cancels on Escape, on another button, or when no
/// button began it.
fn the_drop_source_drops_on_release_and_cancels_otherwise() {
    const LEFT: u32 = 0x01;
    const RIGHT: u32 = 0x02;
    const CONTROL: u32 = 0x08;
    let rows = [
        (false, LEFT, LEFT, DragContinuation::Continue),
        (false, LEFT | CONTROL, LEFT, DragContinuation::Continue),
        (false, CONTROL, LEFT, DragContinuation::Drop),
        (false, 0, RIGHT, DragContinuation::Drop),
        (true, LEFT, LEFT, DragContinuation::Cancel),
        (false, LEFT | RIGHT, LEFT, DragContinuation::Cancel),
        (false, 0, 0, DragContinuation::Cancel),
        (false, LEFT, 0, DragContinuation::Cancel),
    ];
    for (escape, keys, began, expected) in rows {
        assert_eq!(
            continue_drag(escape, keys, began),
            expected,
            "escape {escape} keys {keys:#x} began {began:#x}"
        );
    }
}

/// OLE's loop carries a drag only on the mouse buttons held as it starts:
/// none held leaves the drag in its window for now, and a pen or touch
/// contact on every Windows device.
fn the_os_loop_carries_only_a_drag_a_mouse_button_holds() {
    use flui_platform::UnsupportedReason::{NotOnThisPlatform, Unavailable};
    use flui_platform::input::pointer::{PenTool, PointerKind};
    const LEFT: u32 = 0x01;
    const SHIFT: u32 = 0x04;
    let pen = PointerKind::Pen { tool: PenTool::Tip };
    let rows = [
        (None, LEFT, Ok(LEFT)),
        (Some(PointerKind::Mouse), LEFT | SHIFT, Ok(LEFT)),
        (Some(PointerKind::Mouse), SHIFT, Err(Unavailable)),
        (Some(PointerKind::Mouse), 0, Err(Unavailable)),
        (Some(pen), LEFT, Err(NotOnThisPlatform)),
        (Some(PointerKind::Touch), LEFT, Err(NotOnThisPlatform)),
    ];
    for (kind, held, expected) in rows {
        assert_eq!(os_loop_buttons(kind, held), expected, "{kind:?} {held:#x}");
    }
}

#[test]
fn ole_drag_drop_contracts() {
    crate::table_test::run_table(
        "ole_drag_drop",
        &[
            ("effects_map_both_ways", effects_map_both_ways),
            (
                "formats_map_to_clipboard_formats_and_back",
                formats_map_to_clipboard_formats_and_back,
            ),
            (
                "an_offer_lists_each_format_once_then_the_identity",
                an_offer_lists_each_format_once_then_the_identity,
            ),
            (
                "payloads_round_trip_through_their_clipboard_formats",
                payloads_round_trip_through_their_clipboard_formats,
            ),
            (
                "foreign_allocations_decode_within_their_bounds",
                foreign_allocations_decode_within_their_bounds,
            ),
            (
                "the_drop_source_drops_on_release_and_cancels_otherwise",
                the_drop_source_drops_on_release_and_cancels_otherwise,
            ),
            (
                "the_os_loop_carries_only_a_drag_a_mouse_button_holds",
                the_os_loop_carries_only_a_drag_a_mouse_button_holds,
            ),
        ],
    );
}

/// Bytes another process put in a clipboard format: anything, or for
/// `CF_HTML` an offset header with arbitrary offsets ahead of anything, or for
/// `CF_HDROP` a list of files with a few bytes changed.
#[cfg(not(target_arch = "wasm32"))]
fn foreign_bytes() -> impl proptest::strategy::Strategy<Value = Vec<u8>> {
    use proptest::prelude::*;
    let html = (any::<u32>(), any::<u32>(), any::<u32>(), any::<u32>(), proptest::collection::vec(any::<u8>(), 0..128))
        .prop_map(|(start_html, end_html, start, end, body)| {
            let mut bytes = format!(
                "Version:0.9\r\nStartHTML:{start_html}\r\nEndHTML:{end_html}\r\nStartFragment:{}\r\nEndFragment:{}\r\n",
                start % 256,
                end % 256,
            )
            .into_bytes();
            bytes.extend_from_slice(&body);
            bytes
        });
    // A file list as Explorer writes one, or an older program in ANSI, with a few bytes changed.
    let path = r"[A-Z]:\\[ -~é東]{0,12}".prop_map(PathBuf::from);
    let edit = (any::<prop::sample::Index>(), any::<u8>());
    let files = (
        proptest::collection::vec(path, 1..4),
        any::<bool>(),
        proptest::collection::vec(edit, 0..3),
    )
        .prop_map(|(paths, is_wide, edits)| {
            let mut bytes = if is_wide {
                let paths: Vec<_> = paths.iter().map(PathBuf::as_path).collect();
                encode_paths(&paths)
            } else {
                let mut bytes = encode_paths(&[]);
                bytes.truncate(20);
                bytes[16] = 0;
                for path in &paths {
                    bytes.extend_from_slice(path.as_os_str().as_encoded_bytes());
                    bytes.push(0);
                }
                bytes.push(0);
                bytes
            };
            for (at, byte) in edits {
                let at = at.index(bytes.len());
                bytes[at] = byte;
            }
            bytes
        });
    prop_oneof![proptest::collection::vec(any::<u8>(), 0..256), html, files]
}

/// What another process put in each clipboard format decodes within its
/// size or fails typed ([`super::foreign_bytes_decode_within_their_size_or_fail_typed`]).
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn foreign_bytes_decode_within_their_size_or_fail_typed() {
    let goals = Goals::new();
    let outcomes = [
        (NativeFormat::UnicodeText, TransferFormat::Text),
        (NativeFormat::Html, TransferFormat::Html),
        (NativeFormat::FileDrop, TransferFormat::UriList),
    ]
    .map(|(native, format)| {
        let read = goals.must(format!("{native:?} was read"));
        let refused = goals.must(format!("{native:?} was refused"));
        (native, format, read, refused)
    });
    let ansi = goals.must("a list of files in the ANSI encoding was read");
    let wide = goals.must("a list of files in UTF-16 was read");
    proptest::proptest!(|(bytes in foreign_bytes())| {
        super::foreign_bytes_decode_within_their_size_or_fail_typed(&bytes);
        for (native, format, read, refused) in &outcomes {
            let is_read = decode(native, format, &bytes).is_ok();
            read.reach_if(is_read);
            refused.reach_if(!is_read);
            if is_read && *native == NativeFormat::FileDrop {
                let is_wide = bytes[16..20] != [0; 4];
                wide.reach_if(is_wide);
                ansi.reach_if(!is_wide);
            }
        }
    });
}
