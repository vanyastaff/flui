//! What a drag's pasteboard types offer, and the order of AppKit's calls, with no AppKit.

use flui_platform::transfer::data::Mime;

use super::*;

/// A view: a window, or a popup of it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum View {
    Window,
    Popup,
}

type Session = Drops<View, &'static str>;

fn at(x: f64, allowed: TransferActions) -> At {
    At {
        position: Point::new(x, 2.0),
        allowed,
    }
}

const BOTH: TransferActions = TransferActions::COPY.union(TransferActions::LINK);

fn accepts(action: TransferActions) -> DropFeedback {
    DropFeedback {
        accept: Some(action),
    }
}

/// A drag of text over `view`, and its offer's id.
fn entered(drops: &mut Session, view: View) -> DataTransferId {
    let events = drops.enter(view, vec![TransferFormat::Text], at(1.0, BOTH));
    match events.last() {
        Some((over, DragDropEvent::Entered { offer, .. })) if *over == view => offer.id(),
        other => panic!("the drag entered {view:?}, not {other:?}"),
    }
}

#[test]
fn a_drags_types_offer_each_format_once_in_the_sources_order() {
    let image = |mime: &str| TransferFormat::Image {
        mime: Mime::new(mime),
    };
    let custom = |mime: &str| TransferFormat::Custom {
        mime: Mime::new(mime),
    };
    let cases: [(&[&str], Vec<TransferFormat>); 5] = [
        // A file of Finder, with the names AppKit adds for older applications.
        (
            &[
                "public.file-url",
                "NSFilenamesPboardType",
                "public.utf8-plain-text",
                "NSStringPboardType",
            ],
            vec![TransferFormat::UriList, TransferFormat::Text],
        ),
        // A link and an image of a browser.
        (
            &[
                "public.html",
                "public.url",
                "public.url-name",
                "public.tiff",
            ],
            vec![
                TransferFormat::Html,
                TransferFormat::UriList,
                image("image/tiff"),
            ],
        ),
        // A file and a link are one list.
        (
            &["public.url", "public.file-url"],
            vec![TransferFormat::UriList],
        ),
        // The type an application wrote a media type under.
        (
            &[
                "com.adobe.pdf",
                "application/x-flui-node",
                "com.apple.private",
            ],
            vec![custom("application/pdf"), custom("application/x-flui-node")],
        ),
        (&[], Vec::new()),
    ];
    for (types, formats) in cases {
        assert_eq!(offered(types.iter().copied()), formats, "{types:?}");
    }
}

#[test]
fn a_drag_offers_no_more_types_than_every_host_reads() {
    let names: Vec<String> = (0..crate::host::MAX_OFFERED_TYPES + 7)
        .map(|n| format!("application/x-{n}"))
        .collect();
    let read = offered(names.iter().map(String::as_str));
    assert_eq!(read.len(), crate::host::MAX_OFFERED_TYPES);
    let long = format!("application/{}", "x".repeat(crate::host::MAX_TYPE_LEN));
    assert_eq!(offered([long.as_str()]), []);
}

#[test]
fn a_drag_is_answered_from_the_targets_feedback_and_the_sources_actions() {
    let mut drops = Session::default();
    let id = entered(&mut drops, View::Window);
    assert_eq!(drops.answer(&View::Window), None, "nobody answered yet");
    drops.update_feedback(id, accepts(TransferActions::LINK));
    assert_eq!(drops.answer(&View::Window), Some(TransferActions::LINK));
    assert_eq!(drops.answer(&View::Popup), None, "it is not over the popup");

    // The user holds a key that leaves the copy alone.
    let moved = drops.update(&View::Window, at(1.0, TransferActions::COPY));
    assert!(matches!(
        moved,
        Some((
            View::Window,
            DragDropEvent::Moved {
                allowed: TransferActions::COPY,
                ..
            }
        ))
    ));
    assert_eq!(drops.answer(&View::Window), None);
}

#[test]
fn a_resting_drag_delivers_nothing() {
    let mut drops = Session::default();
    entered(&mut drops, View::Window);
    assert!(drops.update(&View::Window, at(1.0, BOTH)).is_none());
    assert!(drops.update(&View::Window, at(3.0, BOTH)).is_some());
    assert!(drops.update(&View::Window, at(3.0, BOTH)).is_none());
}

/// From the window onto a popup of it, in either order of AppKit's two calls.
#[test]
fn a_drag_that_enters_another_view_leaves_the_first_once() {
    let mut drops = Session::default();
    let window = entered(&mut drops, View::Window);
    let events = drops.enter(View::Popup, vec![TransferFormat::Text], at(9.0, BOTH));
    assert!(
        matches!(
            events.as_slice(),
            [
                (View::Window, DragDropEvent::Exited { id }),
                (View::Popup, DragDropEvent::Entered { .. }),
            ] if *id == window
        ),
        "{events:?}"
    );
    assert!(
        drops.leave(|over| *over == View::Window).is_none(),
        "the late exit is of a view it left"
    );
    let popup = drops.leave(|over| *over == View::Popup);
    assert!(matches!(
        popup,
        Some((View::Popup, DragDropEvent::Exited { .. }))
    ));
    assert!(drops.leave(|_| true).is_none());
}

#[test]
fn a_taken_drop_is_read_until_it_is_concluded() {
    let mut drops = Session::default();
    let id = entered(&mut drops, View::Window);
    drops.update_feedback(id, accepts(BOTH));
    let first = RepresentationIndex(0);
    assert!(matches!(
        drops.source(id, first),
        Err(TransferError::SourceGone)
    ));

    let (event, taken) = drops
        .perform(&View::Window, at(4.0, BOTH), "the board")
        .expect("the drag is over the window");
    assert!(taken);
    assert!(
        matches!(
            event,
            (View::Window, DragDropEvent::Dropped { id: dropped, action: TransferActions::COPY, position: Some(at) })
                if dropped == id && at == Point::new(4.0, 2.0)
        ),
        "{event:?}"
    );
    assert!(drops.leave(|_| true).is_none(), "a drop is no exit");
    assert!(matches!(
        drops.source(id, first),
        Ok((&"the board", TransferFormat::Text))
    ));
    let past = RepresentationIndex(1);
    assert!(matches!(
        drops.source(id, past),
        Err(TransferError::UnknownRepresentation { .. })
    ));

    // The next drag comes before the target is done with the drop.
    let next = entered(&mut drops, View::Window);
    assert_eq!(drops.conclude(id), Some("the board"));
    assert!(matches!(
        drops.source(id, first),
        Err(TransferError::StaleOffer(_))
    ));
    drops.update_feedback(next, accepts(TransferActions::COPY));
    assert_eq!(drops.answer(&View::Window), Some(TransferActions::COPY));

    // A target that concludes the drag over it hears nothing more of it.
    assert_eq!(drops.conclude(next), None);
    assert!(drops.leave(|_| true).is_none());
}

#[test]
fn a_refused_drop_leaves_and_is_not_read() {
    let mut drops = Session::default();
    let id = entered(&mut drops, View::Window);
    // Accepted as a copy, and dropped with only a link permitted.
    drops.update_feedback(id, accepts(TransferActions::COPY));
    let (event, taken) = drops
        .perform(&View::Window, at(1.0, TransferActions::LINK), "the board")
        .expect("the drag is over the window");
    assert!(!taken);
    assert!(matches!(event, (View::Window, DragDropEvent::Exited { id: left }) if left == id));
    assert!(matches!(
        drops.source(id, RepresentationIndex(0)),
        Err(TransferError::StaleOffer(_))
    ));
    assert!(
        drops
            .perform(&View::Window, at(1.0, BOTH), "again")
            .is_none()
    );
}
